/** Words on the page, as ranges to highlight. No element is changed. Only what is inside `data-find` counts, as in find.ts. */
import { fold, long, places } from "./find";

const BLOCK = "p, li, pre, td, th, h1, h2, h3, h4, h5, h6, div, blockquote, summary, [data-find]";

/** Every place under `root` with these words, already folded, in the order they are read. */
export function marks(root: Element, words: string): Range[] {
  const hits: Range[] = [];
  // Bold and code split a line into several nodes, and the words can go across them.
  let line: Text[] = [];
  function end() {
    let [i, before] = [0, 0];
    const text = fold(line.map((n) => n.data).join(""));
    for (const at of places(text, words)) {
      const to = at + long(text, at, words);
      const range = new Range();
      while (before + line[i].length <= at) before += line[i++].length;
      range.setStart(line[i], at - before);
      while (before + line[i].length < to) before += line[i++].length;
      range.setEnd(line[i], to - before);
      hits.push(range);
    }
    line = [];
  }
  for (const area of root.matches("[data-find]") ? [root] : root.querySelectorAll("[data-find]")) {
    const walk = document.createTreeWalker(area, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
    let box: Element | null = null;
    while (walk.nextNode()) {
      const node = walk.currentNode;
      if (node instanceof Text) {
        const its = node.parentElement!.closest(BLOCK);
        if (its !== box) end();
        box = its;
        line.push(node);
      } else if (node.nodeName === "BR") end();
    }
    end();
  }
  return hits;
}

/** The first of these rows that reaches below `edge`. They are in order, so few of them have to be measured. */
export function firstBelow(rows: ArrayLike<Element>, edge: number): number {
  let [low, high] = [0, rows.length];
  while (low < high) {
    const mid = (low + high) >> 1;
    if (rows[mid].getBoundingClientRect().bottom <= edge) low = mid + 1;
    else high = mid;
  }
  return low;
}
