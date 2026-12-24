import { marked, type Token } from "marked";
import { changes } from "./diff";
import type { AskItem, Item, ToolItem } from "./types";
import { answered, asked, inside, plain, printed, replied, tool } from "./words";

/** A row in the transcript: one thing said, or the steps between two texts. A message not yet on the server has its UUID as key. */
export type Row = { key: number | string; item: Exclude<Item, ToolItem> } | { key: number | string; tools: ToolItem[] };
/** An item with matches, and how many. */
export interface Hit {
  row: number | string;
  id: number | string;
  item: Item;
  /** Its place among everything in the thread. */
  at: number;
  n: number;
}

const NAMED: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: " " };
const letters = (s: string) => s.replace(/&(?:#(\d{1,6})|#x([\da-f]{1,5})|(\w+));/gi, (all, ten, hex, name) => (name ? (NAMED[name] ?? all) : String.fromCodePoint(ten ? +ten : parseInt(hex, 16))));
const inline = (tokens: Token[]): string =>
  tokens.map((t) => (t.type === "br" ? "\n" : /^(html|image|checkbox)$/.test(t.type) ? "" : "tokens" in t && t.tokens ? inline(t.tokens) : "text" in t ? (t.type === "text" ? letters(t.text) : t.text) : "")).join("");
const untagged = (s: string) => letters(s.replace(/<!--[^]*?-->|<(script|style)\b[^]*?<\/\1>/gi, "").replace(/<[^>]*>/g, "\n"));
const block = (t: any): string[] => {
  if (t.type === "list") return t.items.flatMap((i: any) => i.tokens.flatMap(block));
  if (t.type === "blockquote") return t.tokens.flatMap(block);
  if (t.type === "table") return [t.header, ...t.rows].flat().map((c: any) => inline(c.tokens));
  if (t.type === "html") return [untagged(t.text)];
  if (t.type === "code") return [t.text];
  return /^(paragraph|heading|text)$/.test(t.type) ? [inline(t.tokens ?? [t])] : [];
};
/** A reply's words as `html` in markdown.ts shows them, a line for each paragraph, cell and list item. */
export const prose = (text: string) => marked.lexer(text, { gfm: true, breaks: true }).flatMap(block).join("\n");

/** Lower case, letter for letter: a position here is the same position in the text itself. */
export function fold(text: string): string {
  const low = text.toLowerCase().replaceAll("\u00a0", " ");
  return low.length === text.length ? low : Array.from(text, (c) => (c.toLowerCase().length === c.length ? c.toLowerCase() : c)).join("").replaceAll("\u00a0", " ");
}

/** Where the words begin, both already folded. */
export function places(text: string, words: string): number[] {
  const all: number[] = [];
  for (let at = words ? text.indexOf(words) : -1; at >= 0; at = text.indexOf(words, at + words.length)) all.push(at);
  return all;
}

/** What a tool's line says that is not repeated when it opens. */
export function titled(t: ToolItem, cwd: string): string {
  const { what } = tool(t.name, t.input);
  return body(t, cwd).includes(what) ? "" : what;
}
/** What an opened tool shows. Must be the same as in ToolLine.svelte. */
function body(t: ToolItem, cwd: string): string {
  const lines = changes(t.name, t.input);
  if (!lines) return [t.input?.command || asked(t, cwd), printed(t)].join("\n");
  return [inside(t.input.file_path ?? "", cwd), ...lines.map((l) => `${l.sign} ${l.text}`), t.status === "failed" ? t.output : ""].join("\n");
}

/** Everything an item shows when nothing in it is folded away. */
export function shown(i: Item, cwd: string, alone: boolean): string {
  if (i.kind === "tool") return [titled(i, cwd), body(i, cwd)].join("\n");
  if (i.kind === "text") return prose(i.text);
  if (i.kind === "turn") return i.error ? [plain(i.error), i.error].join("\n") : "";
  if (i.kind !== "ask") return i.text;
  if (i.what === "plan") return [prose(String(i.input.plan ?? "")), answered(i)].join("\n");
  if (i.what === "permission") return answered(i, alone);
  return [...(i.input.questions ?? []).flatMap((q: { question: string }) => [q.question, replied(i, q.question)]), answered(i)].join("\n");
}

/** Counts matches in a thread, and reads only what has changed since the last time. */
export class Finder {
  #kept = new WeakMap<Item, { state: unknown[]; low: string; words?: string; n: number }>();
  /** How many items had to be read. */
  read = 0;

  /** Pauses after each item, so that whoever asks can leave time for the window. `told` as in `decisions`. */
  *look(rows: Row[], words: string, cwd: string, told: Set<number>): Generator<void, Hit[]> {
    const hits: Hit[] = [];
    let at = 0;
    for (const row of rows) {
      for (const item of "tools" in row ? row.tools : [row.item]) {
        const alone = !told.has(item.id);
        // A new version of an item replaces it, except for text being written.
        const state = item.kind === "text" ? [item.text] : [alone];
        let kept = this.#kept.get(item);
        if (!kept || kept.state.some((s, i) => s !== state[i])) {
          this.#kept.set(item, (kept = { state, low: fold(shown(item, cwd, alone)), n: 0 }));
          this.read++;
        }
        if (kept.words !== words) Object.assign(kept, { words, n: places(kept.low, words).length });
        if (kept.n) hits.push({ row: row.key, id: item.id, item, at, n: kept.n });
        at++;
        yield;
      }
    }
    return hits;
  }
}

/** The line a match is on, cut to what is worth hearing. */
export function around(text: string, at: number): string {
  const [from, to] = [text.lastIndexOf("\n", at - 1) + 1, text.indexOf("\n", at)];
  const line = text.slice(from, to < 0 ? undefined : to);
  const start = Math.max(0, at - from - 40);
  return (start ? "…" : "") + line.slice(start, start + 120).trim() + (line.length > start + 120 ? "…" : "");
}
