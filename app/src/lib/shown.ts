/** A stretch of a text. With `code` it is characters that the eye would miss, or that move what is around them, and `code` says which. */
export interface Piece {
  text: string;
  code?: string;
}

// Controls, format characters, blanks that are not a space, separators of lines and everything that Unicode says to draw
// as nothing. Then a few that fonts leave blank. A tab and a line feed show as what they are.
const HIDDEN = String.raw`[[\p{Cc}--[\t\n]]\p{Cf}\p{Zl}\p{Zp}[\p{Zs}--[ ]]\p{Default_Ignorable_Code_Point}\u2800\ufffc\u{16fe4}\u{1d159}]`;
// Where they belong: inside an emoji, and between letters in the scripts that are written with them.
const INDIC = ["Devanagari", "Bengali", "Gurmukhi", "Gujarati", "Oriya", "Tamil", "Telugu", "Kannada", "Malayalam", "Sinhala"].map((s) => `\\p{Script=${s}}`).join("");
const ARABIC = String.raw`\p{Script=Arabic}\p{Script=Syriac}`;
// Only asked where one can begin, since WebKit is slow to say no. Digits begin one too, in the form with a frame around it.
const EMOJI = String.raw`[0-9#*]\ufe0f\u20e3|(?![0-9#*])(?=\p{Emoji})\p{RGI_Emoji}`;
const BELONGS = String.raw`${EMOJI}|(?<=[${ARABIC}]\p{M}{0,8})\u200c(?=[${ARABIC}])|(?<=[${INDIC}]\p{M}{0,8})[\u200c\u200d](?=[${INDIC}])`;
const hidden = new RegExp(HIDDEN, "gv");
const both = new RegExp(`${BELONGS}|(?<miss>${HIDDEN})`, "gv");
const onLine = new RegExp(`${BELONGS}|(?<miss>${HIDDEN}|[\\t\\n])`, "gv");
/** More marks than this in one text help nobody. */
const MOST = 200;
/** What is left of the marks that may be drawn for a whole request, however many texts it has. More would hold up the window. */
export interface Room {
  left: number;
}
export const room = (): Room => ({ left: 10 * MOST });

const name = (c: string) => "U+" + c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0");

/**
 * Texts split so that every character the eye would miss can be drawn by its name. The same one many times in a row is one mark.
 * When the texts together have too many, one mark says how many more there are and the rest are left out.
 */
export function split(texts: string[], line = false, whole: Room = room()): Piece[][] {
  let own = MOST;
  let more = 0;
  let rest: Piece | undefined;
  const all = texts.map((text) => {
    if (text.search(hidden) < 0 && !(line && /[\t\n]/.test(text))) return [{ text }];
    const out: Piece[] = [];
    const add = (part: string) => {
      const last = out.at(-1);
      if (last && !last.code) last.text += part;
      else if (part) out.push({ text: part });
    };
    let from = 0;
    let run: { piece: Piece; name: string; times: number } | undefined;
    for (const m of text.matchAll(line ? onLine : both)) {
      const c = m.groups!.miss;
      if (!c) continue;
      if (m.index > from) run = undefined;
      add(text.slice(from, m.index));
      from = m.index + c.length;
      if (run?.name === name(c)) {
        run.piece.text += c;
        run.piece.code = `${run.name} ×${++run.times}`;
      } else if (own && whole.left) {
        own--;
        whole.left--;
        run = { piece: { text: c, code: name(c) }, name: name(c), times: 1 };
        out.push(run.piece);
      } else {
        run = undefined;
        more++;
        if (!rest) out.push((rest = { text: "", code: "" }));
        rest.code = `${more} more hidden characters, not marked`;
      }
    }
    add(text.slice(from));
    return out;
  });
  return all;
}

/** One text split. Windows line endings all through it are told once, at the end. */
export function pieces(text: string, line = false, whole?: Room): Piece[] {
  if (line || !windows(text)) return split([text], line, whole)[0];
  return [...split([text.replaceAll("\r\n", "\n")], false, whole)[0], { text: "", code: "Windows line endings" }];
}

/** Every line break is the kind Windows uses. */
export const windows = (text: string) => text.includes("\r\n") && !/(^|[^\r])\n/.test(text);

/** The text without what the eye would miss. */
export const bare = (text: string) => text.replace(hidden, "");
