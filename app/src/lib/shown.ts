/** A stretch of a text. With `code` it is one character that the eye would miss, or that moves what is around it. */
export interface Piece {
  text: string;
  code?: string;
}

// Controls, format characters, blanks that are not a space, separators of lines and everything that Unicode says to draw
// as nothing. A tab and a line feed show as what they are.
const HIDDEN = String.raw`[[\p{Cc}--[\t\n]]\p{Cf}\p{Zl}\p{Zp}[\p{Zs}--[ ]]\p{Default_Ignorable_Code_Point}\u2800]`;
// Where they belong: inside an emoji, and between letters in the scripts that are written with them.
const INDIC = ["Devanagari", "Bengali", "Gurmukhi", "Gujarati", "Oriya", "Tamil", "Telugu", "Kannada", "Malayalam", "Sinhala"].map((s) => `\\p{Script=${s}}`).join("");
const ARABIC = String.raw`\p{Script=Arabic}\p{Script=Syriac}`;
const BELONGS = String.raw`\p{RGI_Emoji}|(?<=[${ARABIC}]\p{M}*)\u200c(?=[${ARABIC}])|(?<=[${INDIC}]\p{M}*)[\u200c\u200d](?=[${INDIC}])`;
const hidden = new RegExp(HIDDEN, "gv");
const both = new RegExp(`${BELONGS}|(?<miss>${HIDDEN})`, "gv");

const name = (c: string) => "U+" + c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0");

/** A text split so that every character the eye would miss can be drawn by its name. On `line`, breaks and tabs count too. */
export function pieces(text: string, line = false): Piece[] {
  const plain = text.search(hidden) < 0;
  if (plain && !(line && /[\t\n]/.test(text))) return [{ text }];
  const out: Piece[] = [];
  let from = 0;
  const miss = (at: number, c: string) => {
    if (at > from) out.push({ text: text.slice(from, at) });
    out.push({ text: c, code: name(c) });
    from = at + c.length;
  };
  for (const m of text.matchAll(both)) if (m.groups!.miss) miss(m.index, m[0]);
  if (from < text.length || !out.length) out.push({ text: text.slice(from) });
  return line ? out.flatMap((p) => (p.code ? [p] : p.text.split(/([\t\n])/).flatMap((t) => (t === "" ? [] : /[\t\n]/.test(t) ? [{ text: t, code: name(t) }] : [{ text: t }])))) : out;
}

/** The text without what the eye would miss. */
export const bare = (text: string) => text.replace(hidden, "");
