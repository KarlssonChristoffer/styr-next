import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import { Lexer, Marked, Tokenizer } from "marked";

/** How much may still be searched for the ends of marks in the block being drawn. */
let left = 0;
/** When to give up on the block being drawn. Ordinary text of 100,000 characters takes a tenth of this. */
let until = 0;
const LONGEST = 500;

/** Marks that nothing closes each search the rest of their text, which takes seconds when there are thousands. After a while
 * the rest of them are shown as they are written. */
function within<T extends { raw: string }>(find: () => T | undefined, src: string, before: string): T | undefined {
  // These begin nothing, so nothing is searched: a mark before a space, and the one in snake_case.
  const idle = /^(?:\*+|_+|~+)(?:\s|$)/.test(src) || (src[0] === "_" && /[\p{L}\p{N}]/u.test(before));
  if (idle) return find();
  if (left <= 0) return undefined;
  const found = find();
  left -= found?.raw.length ?? src.length;
  return found;
}

const HOW = { gfm: true, breaks: true };
const usual = Tokenizer.prototype;
const marked = new Marked({
  ...HOW,
  async: false,
  tokenizer: {
    // Asked first at every place in a text, so it is where whatever takes too long can be stopped.
    escape(src) {
      if (performance.now() > until) throw new Error("This takes too long to draw.");
      return usual.escape.call(this, src);
    },
    emStrong(src, masked, before = "") {
      return /^[*_]/.test(src) ? within(() => usual.emStrong.call(this, src, masked, before), src, before) : undefined;
    },
    del(src, masked, before = "") {
      return src[0] === "~" ? within(() => usual.del.call(this, src, masked, before), src, before) : undefined;
    },
  },
});

/** Quotes and lists this deep inside each other are not drawn, since every level is read again for the next. */
const DEEP = /^(?:[ \t]*(?:>|(?:[-*+]|\d{1,9}[.)])(?=[ \t]))){100}/m;

/** The block as HTML, not yet safe. What cannot be drawn is shown as it is written. */
export function draw(block: string): string {
  left = 100 * block.length;
  until = performance.now() + LONGEST;
  try {
    if (!DEEP.test(block)) return marked.parse(block) as string;
  } catch {
    // Too much inside each other, or too slow.
  }
  return `<pre><code>${block.replace(/&/g, "&amp;").replace(/</g, "&lt;")}</code></pre>`;
}

/** Splits a text into its paragraphs, lists and code blocks, so a growing answer only redraws its last one. */
export function blocks(text: string): string[] {
  try {
    // Only the blocks. What is in them is read when they are drawn.
    if (!DEEP.test(text)) return new Lexer(HOW).blockTokens(text.replace(/\r\n?/g, "\n")).filter((t) => t.type !== "space").map((t) => t.raw);
  } catch {
    // Too much inside each other.
  }
  return [text];
}

/** The end of a text still being written, with what has only been opened closed, so its marks never flash by. */
export function settled(block: string): string {
  if (/^\s*(```|~~~)/.test(block)) return block;
  // An open link is at the very end. Looking further back would take long in a long line.
  const at = Math.max(0, block.length - 4000);
  let s = block.slice(0, at) + block.slice(at).replace(/!?\[([^\]\n]*)\]\([^)\n]*$/, "$1").replace(/!?\[([^\]\n]*)\]?$/, "$1");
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
  const raw = draw(block);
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
