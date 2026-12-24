import { marked, type Token } from "marked";
import { changes } from "./diff";
import type { Item, ToolItem } from "./types";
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
// The names in HTML 4. First those that follow one another from ¡ to ÿ, then the rest with their letters.
"iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm raquo frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml times Oslash Ugrave Uacute Ucirc Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig ccedil egrave eacute ecirc euml igrave iacute icirc iuml eth ntilde ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc uuml yacute thorn yuml"
  .split(" ").forEach((name, i) => (NAMED[name] = String.fromCharCode(161 + i)));
"OEligŒ oeligœ ScaronŠ scaronš YumlŸ fnofƒ circˆ tilde˜ AlphaΑ BetaΒ GammaΓ DeltaΔ EpsilonΕ ZetaΖ EtaΗ ThetaΘ IotaΙ KappaΚ LambdaΛ MuΜ NuΝ XiΞ OmicronΟ PiΠ RhoΡ SigmaΣ TauΤ UpsilonΥ PhiΦ ChiΧ PsiΨ OmegaΩ alphaα betaβ gammaγ deltaδ epsilonε zetaζ etaη thetaθ iotaι kappaκ lambdaλ muμ nuν xiξ omicronο piπ rhoρ sigmafς sigmaσ tauτ upsilonυ phiφ chiχ psiψ omegaω thetasymϑ upsihϒ pivϖ ndash– mdash— lsquo‘ rsquo’ sbquo‚ ldquo“ rdquo” bdquo„ dagger† Dagger‡ bull• hellip… permil‰ prime′ Prime″ lsaquo‹ rsaquo› oline‾ frasl⁄ euro€ imageℑ weierp℘ realℜ trade™ alefsymℵ larr← uarr↑ rarr→ darr↓ harr↔ crarr↵ lArr⇐ uArr⇑ rArr⇒ dArr⇓ hArr⇔ forall∀ part∂ exist∃ empty∅ nabla∇ isin∈ notin∉ ni∋ prod∏ sum∑ minus− lowast∗ radic√ prop∝ infin∞ ang∠ and∧ or∨ cap∩ cup∪ int∫ there4∴ sim∼ cong≅ asymp≈ ne≠ equiv≡ le≤ ge≥ sub⊂ sup⊃ nsub⊄ sube⊆ supe⊇ oplus⊕ otimes⊗ perp⊥ sdot⋅ lceil⌈ rceil⌉ lfloor⌊ rfloor⌋ lang⟨ rang⟩ loz◊ spades♠ clubs♣ hearts♥ diams♦"
  .split(" ").forEach((pair) => (NAMED[pair.slice(0, -1)] = pair.slice(-1)));
const letters = (s: string) => s.replace(/&(?:#(\d{1,6})|#x([\da-f]{1,5})|(\w+));/gi, (all, ten, hex, name) => (name ? (Object.hasOwn(NAMED, name) ? NAMED[name] : all) : String.fromCodePoint(ten ? +ten : parseInt(hex, 16))));
/** Tags that `html` in markdown.ts takes away with everything in them. */
const GONE = "script|style|iframe|noscript|noembed|noframes|template|audio|video|xmp";
const OPENS = new RegExp(`^<(${GONE})\\b`, "i");
const HIDDEN = new RegExp(`<!--[^]*?-->|<(${GONE})\\b[^]*?(?:</\\1\\s*>|$)`, "gi");
function inline(tokens: Token[]): string {
  let [text, gone] = ["", ""];
  for (const t of tokens) {
    if (gone) {
      if (t.type === "html" && t.raw.toLowerCase().startsWith(`</${gone}`)) gone = "";
    } else if (t.type === "html") {
      gone = OPENS.exec(t.raw)?.[1].toLowerCase() ?? "";
      if (/^<br\b/i.test(t.raw)) text += "\n";
    } else if (t.type === "br") text += "\n";
    else if (t.type === "image" || t.type === "checkbox") continue;
    else if ("tokens" in t && t.tokens) text += inline(t.tokens);
    else if ("text" in t) text += t.type === "text" ? letters(t.text) : t.text;
  }
  return text;
}
const untagged = (s: string) => letters(s.replace(HIDDEN, "").replace(/<[^>]*>/g, "\n"));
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

/** Where the words begin, both already folded. An "å" can also be stored as an "a" and a ring: `long` is how much a match takes. */
export function places(text: string, words: string): number[] {
  const all: number[] = [];
  const forms = new Set([words.normalize("NFC"), words.normalize("NFD")]);
  for (const form of words ? forms : []) for (let at = text.indexOf(form); at >= 0; at = text.indexOf(form, at + form.length)) all.push(at);
  return forms.size > 1 ? all.sort((a, b) => a - b) : all;
}
export const long = (text: string, at: number, words: string) => [words.normalize("NFC"), words.normalize("NFD")].find((form) => text.startsWith(form, at))!.length;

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

interface Kept {
  /** The text, or whether an answer stands alone. Another value means that the item has to be read again. */
  state: unknown;
  /** What a reply is written as, without the marks that can split a word. */
  raw?: string;
  /** Something else in it can split a word: a link, a tag or a letter by its name or number. */
  split?: boolean;
  low?: string;
  words?: string;
  n: number;
}

/** Counts matches in a thread, and reads only what has changed since the last time. */
export class Finder {
  #kept = new WeakMap<Item, Kept>();
  /** How many items had to be read in full. */
  read = 0;

  /**
   * Goes on from item number `start` to the end, and then back from there to the beginning, so the nearest match comes first.
   * Pauses after each item, so that whoever asks can leave time for the window. `told` as in `decisions`.
   */
  *look(rows: Row[], words: string, cwd: string, told: Set<number>, start = 0): Generator<Hit | undefined, Hit[]> {
    const all = rows.flatMap((row) => ("tools" in row ? row.tools : [row.item]).map((item) => ({ row: row.key, item })));
    const parts = words.normalize("NFC").match(/[\p{L}\p{N}]+/gu) ?? [];
    const hits: Hit[] = [];
    for (let i = 0; i < all.length; i++) {
      const at = i < all.length - start ? start + i : all.length - 1 - i;
      const { row, item } = all[at];
      const kept = this.#keep(item, cwd, !told.has(item.id));
      if (kept.words !== words) {
        // Taking a reply apart is slow, above all in WebKit. Most cannot have the words.
        const may = kept.low !== undefined || kept.split || parts.every((p) => kept.raw!.includes(p));
        Object.assign(kept, { words, n: may ? places(this.#low(item, kept, cwd), words).length : 0 });
      }
      const hit = kept.n ? { row, id: item.id, item, at, n: kept.n } : undefined;
      if (hit) hits.push(hit);
      yield hit;
    }
    return hits.sort((a, b) => a.at - b.at);
  }

  #keep(item: Item, cwd: string, alone: boolean): Kept {
    // A new version of an item replaces it, except for text being written.
    const state = item.kind === "text" ? item.text : alone;
    let kept = this.#kept.get(item);
    if (kept?.state === state) return kept;
    kept = { state, n: 0 };
    if (item.kind === "text") {
      kept.raw = fold(item.text).normalize("NFC").replace(/[*_`~\\]/g, "");
      kept.split = /<|&#?\w+;|[\p{L}\p{N})\]]!?\[|[)\]][\p{L}\p{N}]/u.test(kept.raw);
    } else {
      this.read++;
      kept.low = fold(shown(item, cwd, alone));
    }
    this.#kept.set(item, kept);
    return kept;
  }
  #low(item: Item, kept: Kept, cwd: string): string {
    if (kept.low === undefined) {
      this.read++;
      kept.low = fold(shown(item, cwd, true));
    }
    return kept.low;
  }
}

/** The line a match is on, cut to what is worth hearing. */
export function around(text: string, at: number): string {
  const [from, to] = [text.lastIndexOf("\n", at - 1) + 1, text.indexOf("\n", at)];
  const line = text.slice(from, to < 0 ? undefined : to);
  const start = Math.max(0, at - from - 40);
  return (start ? "…" : "") + line.slice(start, start + 120).trim() + (line.length > start + 120 ? "…" : "");
}
