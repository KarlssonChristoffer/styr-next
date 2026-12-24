import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import { Lexer, Marked, Tokenizer, type Token } from "marked";

/** How much may still be searched for the ends of marks in the block being drawn. */
let left = 0;
/** When to give up on the text being read. Ordinary text of 100,000 characters takes a tenth of this. */
let until = 0;
const LONGEST = 500;
/** Cells and tags that may still be made. Ordinary text of 100,000 characters has fewer. */
let cells = 0;
let tags = 0;

function begin(text: string) {
  left = 100 * text.length;
  until = performance.now() + LONGEST;
  cells = 100_000;
  tags = 5000;
}

function slow(yes: boolean) {
  if (yes) throw new Error("This takes too long to draw.");
}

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
    // These two are asked first at every place in a text, so there whatever takes too long can be stopped.
    space(src) {
      slow(performance.now() > until);
      return usual.space.call(this, src);
    },
    escape(src) {
      slow(performance.now() > until);
      return usual.escape.call(this, src);
    },
    // Every row is filled up to the width of the first, so a small text can make millions of cells.
    table(src) {
      const [first, second] = src.split("\n", 2);
      if (first.includes("|") && second?.includes("-")) {
        const end = src.search(/\n[ \t]*(?:\n|$)/);
        const rows = (end < 0 ? src : src.slice(0, end)).split("\n").length;
        const found = rows * first.split("|").length;
        slow(found > cells);
        cells -= found;
      }
      return usual.table.call(this, src);
    },
    // Thousands inside each other take long to make safe.
    tag(src) {
      const found = usual.tag.call(this, src);
      if (found) slow(--tags < 0);
      return found;
    },
    emStrong(src, masked, before = "") {
      return /^[*_]/.test(src) ? within(() => usual.emStrong.call(this, src, masked, before), src, before) : undefined;
    },
    del(src, masked, before = "") {
      return src[0] === "~" ? within(() => usual.del.call(this, src, masked, before), src, before) : undefined;
    },
  },
});

/** Every run of backticks can search all the text for another, before the first place where it could be stopped. */
class Careful extends Lexer {
  override inlineTokens(src: string, tokens?: Token[]) {
    if (src.length > 10_000) slow((src.match(/`+/g)?.length ?? 0) * src.length > 5e8);
    return super.inlineTokens(src, tokens);
  }
}

/** Quotes and lists this deep inside each other are not drawn, since every level is read again for the next. */
const DEEP = /^(?:[ \t]*(?:>|(?:[-*+]|\d{1,9}[.)])(?=[ \t]))){100}/m;

/** The block as HTML, not yet safe. What cannot be drawn is shown as it is written. */
export function draw(block: string): string {
  begin(block);
  try {
    if (!DEEP.test(block)) return marked.parser(new Careful(marked.defaults).lex(block));
  } catch {
    // Too much inside each other, or too slow.
  }
  return `<pre><code>${block.replace(/&/g, "&amp;").replace(/</g, "&lt;")}</code></pre>`;
}

/** Splits a text into its paragraphs, lists and code blocks, so a growing answer only redraws its last one. */
export function blocks(text: string): string[] {
  begin(text);
  try {
    // Only the blocks. What is in them is read when they are drawn.
    if (!DEEP.test(text)) return new Careful(marked.defaults).blockTokens(text.replace(/\r\n?/g, "\n")).filter((t) => t.type !== "space").map((t) => t.raw);
  } catch {
    // Too much inside each other, or too slow.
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
  const page: DocumentFragment = DOMPurify.sanitize(raw, { ALLOWED_URI_REGEXP: SAFE, FORBID_TAGS: ["style", "img", "image", "feimage", "form", "input", "button", "video", "audio"], FORBID_ATTR: ["style", "id"], RETURN_DOM_FRAGMENT: true })!;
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
