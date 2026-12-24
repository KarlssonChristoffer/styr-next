import DOMPurify from "dompurify";
import hljs from "highlight.js/lib/common";
import { marked } from "marked";

/** Splits a text into its paragraphs, lists and code blocks, so a growing answer only redraws its last one. */
export function blocks(text: string): string[] {
  return marked.lexer(text, { gfm: true, breaks: true }).filter((t) => t.type !== "space").map((t) => t.raw);
}

const SAFE = /^(?:https?:|mailto:|#)/i;

/** Safe HTML for one block. `colour` waits until the code is all there. */
export function html(block: string, colour: boolean): string {
  const raw = marked.parse(block, { async: false, gfm: true, breaks: true });
  const page: DocumentFragment = DOMPurify.sanitize(raw, { ALLOWED_URI_REGEXP: SAFE, FORBID_TAGS: ["style", "img", "form", "input", "button", "video", "audio"], FORBID_ATTR: ["style", "class", "id"], ADD_ATTR: ["class"], RETURN_DOM_FRAGMENT: true })!;
  for (const code of page.querySelectorAll("pre > code")) {
    const lang = /language-([\w+#-]+)/.exec(code.className)?.[1] ?? "";
    if (colour && hljs.getLanguage(lang)) code.innerHTML = hljs.highlight(code.textContent ?? "", { language: lang }).value;
    if (lang) code.parentElement!.dataset.lang = lang;
  }
  const box = document.createElement("div");
  box.append(page);
  return box.innerHTML;
}
