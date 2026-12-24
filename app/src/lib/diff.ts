/** `@` is a remark about the lines around it, not one of them. */
export interface Line {
  sign: " " | "+" | "-" | "@";
  text: string;
}

/** The change from one text to another, line by line. */
export function diff(before: string, after: string): Line[] {
  const a = before === "" ? [] : before.replace(/\n$/, "").split("\n");
  const b = after === "" ? [] : after.replace(/\n$/, "").split("\n");
  // Too large to compare in a blink: show it as everything out, everything in.
  if (a.length * b.length > 400_000) return [...a.map((text) => ({ sign: "-", text }) as Line), ...b.map((text) => ({ sign: "+", text }) as Line)];
  const same = Array.from({ length: a.length + 1 }, () => new Uint32Array(b.length + 1));
  for (let i = a.length - 1; i >= 0; i--) for (let j = b.length - 1; j >= 0; j--) same[i][j] = a[i] === b[j] ? same[i + 1][j + 1] + 1 : Math.max(same[i + 1][j], same[i][j + 1]);
  const out: Line[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      out.push({ sign: " ", text: a[i++] });
      j++;
    } else if (i < a.length && (j >= b.length || same[i + 1][j] >= same[i][j + 1])) out.push({ sign: "-", text: a[i++] });
    else out.push({ sign: "+", text: b[j++] });
  }
  return out;
}

/** What an edit tool changed, or null when it is not one. */
export function changes(name: string, input: any): Line[] | null {
  if (name === "Edit") return diff(String(input?.old_string ?? ""), String(input?.new_string ?? ""));
  if (name === "MultiEdit") return (Array.isArray(input?.edits) ? input.edits : []).flatMap((e: any) => diff(String(e.old_string ?? ""), String(e.new_string ?? "")));
  if (name === "Write") return diff("", String(input?.content ?? ""));
  return null;
}

/** Shows letters that are invisible or turn the text around, since they can make it look like something else. */
export const visible = (text: string) =>
  // Tabs are common, and what joins or colours an emoji is harmless.
  text.replace(/[\x00-\x08\x0a-\x1f\x7f-\x9f\u2028-\u202e]|(?![\u200c\u200d\ufe0e\ufe0f])\p{Default_Ignorable_Code_Point}/gu, (c) => `⟨U+${c.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}⟩`);

/** The lines of one file as Git compared them, from its first `@@`. */
export function patch(text: string): Line[] {
  const lines = text.replace(/\n$/, "").split("\n");
  // Every line in a file from Windows ends with a mark. It only matters where some changed lines have it and some do not.
  const ends = new Set(lines.filter((l) => /^[+-]/.test(l)).map((l) => l.endsWith("\r")));
  const mark = ends.size > 1 ? "␍" : "";
  return lines.flatMap((line): Line[] => {
    const part = /^@@ -\S+ \+(\d+)/.exec(line);
    if (part) return Number(part[1]) > 1 ? [{ sign: "@", text: `Line ${part[1]}` }] : [];
    if (line[0] === "\\") return [{ sign: "@", text: "No line break at the end" }];
    return [{ sign: line[0] as Line["sign"], text: visible(line.slice(1).replace(/\r$/, "")) + (line.endsWith("\r") ? mark : "") }];
  });
}
