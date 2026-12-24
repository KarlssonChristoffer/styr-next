/** Finds what could be the name of a file in what an agent writes. Only the server knows if there is one. */
export interface Named {
  name: string;
  line?: number;
}

/** `:42`, `:42:7`, `:42-50`, `#L42` and `#L42-L50`. */
const LINE = /(?::(\d{1,7})(?::\d{1,7})?(?:-\d{1,7})?|#L(\d{1,7})(?:-L?\d{1,7})?)$/;
const LONGEST = 500;

/** For something that would be the whole name, such as a word set as code. */
export function named(text: string): Named | null {
  const whole = text.trim();
  if (!whole || whole.length > LONGEST || /[\n\r\t]|:\/\//.test(whole)) return null;
  const at = LINE.exec(whole);
  const name = at ? whole.slice(0, at.index) : whole;
  // Without a dot or a slash only names such as Makefile and LICENSE, not every word of code.
  if (!/[./\\]/.test(name) && !/^[A-Z][\w-]*$/.test(name)) return null;
  return at ? { name, line: Number(at[1] ?? at[2]) } : { name };
}

/** Names among ordinary words, and where they are. A name with a space in it has to be set as code. */
export function words(text: string): (Named & { from: number; to: number })[] {
  const found = [];
  for (const { 0: word, index: from } of text.matchAll(/[^\s"'`<>()[\]{}|*?,;“”‘’«»]+/g)) {
    if (word.length > LONGEST) continue;
    const bare = word.replace(/[.:!…]+$/, "");
    const one = named(bare);
    // An ending such as .md, or a folder before it. "i.e" is neither.
    if (one && (/[\\/]/.test(one.name) || (/\.[a-z][\w-]*$/i.test(one.name) && !/^\w\.\w$/.test(one.name)))) found.push({ ...one, from, to: from + bare.length });
  }
  return found;
}

export function size(bytes: number): string {
  if (bytes < 1000) return `${bytes} ${bytes === 1 ? "byte" : "bytes"}`;
  const [n, unit] = bytes < 1e6 ? [bytes / 1e3, "kB"] : bytes < 1e9 ? [bytes / 1e6, "MB"] : [bytes / 1e9, "GB"];
  return `${n < 10 ? Math.floor(n * 10) / 10 : Math.floor(n)} ${unit}`;
}
