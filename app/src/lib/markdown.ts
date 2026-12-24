import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import { Marked, marked } from "marked";
import { address, destination } from "./links";
import { split } from "./shown";

/** Splits a text into its paragraphs, lists and code blocks, so a growing answer only redraws its last one. With `exact` as in `html`. */
export function blocks(text: string, exact = false): string[] {
  // Markdown would take a lone carriage return for a line break, and a page drops a null.
  if (exact) text = text.replace(/\r(?!\n)/g, "␍").replaceAll("\0", "␀");
  return marked.lexer(text, { gfm: true, breaks: true }).filter((t) => t.type !== "space").map((t) => t.raw);
}

/** The end of a text still being written, with what has only been opened closed, so its marks never flash by. */
export function settled(block: string): string {
  if (/^\s*(```|~~~)/.test(block)) return block;
  let s = block.replace(/!?\[([^\]\n]*)\]\([^)\n]*$/, "$1").replace(/!?\[([^\]\n]*)\]?$/, "$1");
  for (const mark of ["`", "**"]) {
    if ((s.split(mark).length - 1) % 2 === 0) continue;
    s = s.endsWith(mark) ? s.slice(0, -mark.length) : s.trimEnd() + mark;
  }
  return s.replace(/(^|\s)[*_]$/, "$1");
}

const SAFE = /^(?:https?:|mailto:|#)/i;
// What markdown needs and no more. A reply can neither draw a box over the window, fetch anything nor say something else
// to a screen reader or a tooltip than it shows.
const TAGS = "a abbr b blockquote br caption cite code col colgroup dd del details div dl dt em h1 h2 h3 h4 h5 h6 hr i ins kbd li ol p pre q s samp small span strong sub summary sup table tbody td tfoot th thead tr u ul var".split(" ");
const ONLY = { ALLOWED_URI_REGEXP: SAFE, ALLOWED_TAGS: TAGS, ALLOWED_ATTR: ["align", "class", "colspan", "href", "open", "rowspan", "start"], ALLOW_DATA_ATTR: false, ALLOW_ARIA_ATTR: false, RETURN_DOM_FRAGMENT: true };

const escaped = (raw: string) => raw.replace(/&/g, "&amp;").replace(/</g, "&lt;");
const raw = ({ raw }: { raw: string }) => escaped(raw);
/** For a text the user says yes to: what markdown would leave out is shown as it is written. */
const whole = new Marked({ renderer: { html: raw, def: raw, image: raw } });

// A link to a file goes nowhere as an address, so it is taken away. What it said is kept, for whoever can open the file.
// Tests without a page have no hooks.
DOMPurify.addHook?.("uponSanitizeAttribute", (el, { attrName, attrValue }) => {
  if (attrName !== "href" || el.nodeName !== "A" || SAFE.test(attrValue)) return;
  let file = attrValue.replace(/#(?!L\d).*$/, "");
  try {
    file = decodeURIComponent(file);
  } catch {
    // A name with a lone % in it.
  }
  el.setAttribute("data-file", file);
});

/** Safe HTML for one block. `colour` waits until the code is all there. `exact` shows every character, also those that would not show. */
export function html(block: string, colour: boolean, exact = false): string {
  const page = drawn(block, colour, exact);
  if (exact) reveal(page);
  const box = document.createElement("div");
  box.append(page);
  return box.innerHTML;
}

/** Whether drawing a text leaves out any of its words, such as where a link leads. The number of a list item is drawn, and so is code in a known language. */
export function leavesOut(text: string): boolean {
  const words = (s: string) => s.replace(/[^\p{L}\p{N}]+/gu, "");
  const source = text.replace(/^[ \t>]*\d{1,9}[.)](?=\s)/gm, "").replace(/^([ \t>]*(?:`{3,}|~{3,}))([\w+#-]+)[ \t]*$/gm, (all, fence, lang) => (hljs.getLanguage(lang) ? fence : all));
  return words(source) !== words(blocks(text, true).map((b) => drawn(b, false, true).textContent).join(""));
}

function drawn(block: string, colour: boolean, exact: boolean): DocumentFragment {
  const how = { async: false, gfm: true, breaks: true } as const;
  const raw = exact ? whole.parse(block, how) : marked.parse(block, how);
  const page = DOMPurify.sanitize(raw, ONLY) as unknown as DocumentFragment;
  // Only the language of a code block may stay: any other class could borrow the look of Styr's own buttons.
  for (const el of page.querySelectorAll("[class]")) if (!el.matches("pre > code") || !/^language-[\w+#-]+$/.test(el.className)) el.removeAttribute("class");
  for (const code of page.querySelectorAll("pre > code")) {
    const lang = /language-([\w+#-]+)/.exec(code.className)?.[1] ?? "";
    if (colour && hljs.getLanguage(lang)) code.innerHTML = hljs.highlight(code.textContent ?? "", { language: lang }).value;
    if (lang) code.parentElement!.dataset.lang = lang;
  }
  for (const link of page.querySelectorAll("a[href]")) {
    const to = address(link.getAttribute("href")!);
    link.setAttribute("title", to);
    const tell = destination(link.textContent ?? "", to);
    // Drawn beside the text by Reply.svelte, so that it is not part of what is copied or searched.
    if (tell) link.setAttribute("data-to", tell);
  }
  return page;
}

function reveal(page: DocumentFragment) {
  const walk = document.createTreeWalker(page, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  while (walk.nextNode()) texts.push(walk.currentNode as Text);
  const all = split(texts.map((t) => t.data));
  texts.forEach((text, i) => {
    if (!all[i].some((p) => p.code)) return;
    text.replaceWith(...all[i].map((p) => {
      if (!p.code) return p.text;
      const mark = document.createElement("mark");
      mark.textContent = p.code;
      return mark;
    }));
  });
}
