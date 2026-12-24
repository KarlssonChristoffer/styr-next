import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import { marked } from "marked";

/** Splits a text into its paragraphs, lists and code blocks, so a growing answer only redraws its last one. */
export function blocks(text: string): string[] {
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

/** Safe HTML for one block. `colour` waits until the code is all there. */
export function html(block: string, colour: boolean): string {
  const raw = marked.parse(block, { async: false, gfm: true, breaks: true });
  const page: DocumentFragment = DOMPurify.sanitize(raw, { ALLOWED_URI_REGEXP: SAFE, FORBID_TAGS: ["style", "img", "form", "input", "button", "video", "audio"], FORBID_ATTR: ["style", "id"], RETURN_DOM_FRAGMENT: true })!;
  // Only the language of a code block may stay: any other class could borrow the look of Styr's own buttons.
  for (const el of page.querySelectorAll("[class]")) if (!el.matches("pre > code") || !/^language-[\w+#-]+$/.test(el.className)) el.removeAttribute("class");
  for (const code of page.querySelectorAll("pre > code")) {
    const lang = /language-([\w+#-]+)/.exec(code.className)?.[1] ?? "";
    if (colour && hljs.getLanguage(lang)) code.innerHTML = hljs.highlight(code.textContent ?? "", { language: lang }).value;
    if (lang) code.parentElement!.dataset.lang = lang;
  }
  const box = document.createElement("div");
  box.append(page);
  return box.innerHTML;
}
