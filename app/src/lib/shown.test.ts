import { expect, test } from "vitest";
import { bare, pieces, split } from "./shown";

const codes = (text: string, line = false) => pieces(text, line).flatMap((p) => p.code ?? []);
const c = String.fromCodePoint;

test.each([
  ["a carriage return", 0x0d], ["an escape", 0x1b], ["a non-breaking space", 0xa0], ["a soft hyphen", 0xad], ["a mark of direction", 0x061c],
  ["a blank letter", 0x3164], ["a zero-width space", 0x200b], ["a zero-width joiner", 0x200d], ["a mark of direction", 0x200e], ["a line separator", 0x2028],
  ["a reversal", 0x202e], ["an isolate", 0x2066], ["a blank pattern", 0x2800], ["a wide space", 0x3000], ["a variation", 0xfe0f],
  ["a byte order mark", 0xfeff], ["a tag", 0xe0061],
])("%s (%i) is told by its name", (_, code) => {
  const text = `a${c(code)}b`;
  expect(pieces(text)).toEqual([{ text: "a" }, { text: c(code), code: "U+" + code.toString(16).toUpperCase().padStart(4, "0") }, { text: "b" }]);
  expect(bare(text)).toBe("ab");
});

test("what people write stays as it is", () => {
  const family = "👨‍👩‍👧 ❤️ 1️⃣ 👍🏽 🇸🇪 🏴󠁧󠁢󠁥󠁮󠁧󠁿";
  for (const text of ["", "npm test && echo 'Å Ä Ö é'", "a\tb\nc", family, "שלום עולם", "مرحبا", "می‌خواهم", "क्‍ष", "e\u0301"]) expect(pieces(text)).toEqual([{ text }]);
});

test("a joiner or a variation outside its place does not hide behind an emoji", () => {
  expect(codes("👍\u200d rm")).toEqual(["U+200D"]);
  expect(codes("1\ufe0f")).toEqual(["U+FE0F"]);
  expect(codes("خ\u200cx")).toEqual(["U+200C"]);
});

test("nothing is lost, and a text can carry the name of a character without being one", () => {
  const text = "\u202ea\r\n\r\n\nb\u200b\u200b";
  expect(pieces(text).map((p) => p.text).join("")).toBe(text);
  expect(codes(text)).toEqual(["U+202E", "U+000D", "U+000D", "U+200B ×2"]);
  expect(codes("U+202E")).toEqual([]);
});

test("a name on one line tells of breaks as well", () => {
  expect(codes("a\nb\tc\r", true)).toEqual(["U+000A", "U+0009", "U+000D"]);
  expect(pieces("a\nb", true).map((p) => p.text).join("")).toBe("a\nb");
});

test("very many hidden characters are counted instead of marked one by one", () => {
  const all = split(["a\u200b".repeat(150), "👍🏽b\u202e".repeat(150)]);
  expect(all.flat().filter((p) => p.code)).toHaveLength(201);
  expect(all[1].at(-2)).toEqual({ text: "", code: "100 more hidden characters, not marked" });
  // What is not marked is gone from the text as well, and nothing else is.
  expect(all[1].at(-1)).toEqual({ text: "👍🏽b".repeat(99) });
  expect(codes("\u200b".repeat(60_000))).toEqual(["U+200B ×60000"]);
});

test("Windows line endings are told once, and one that differs by itself", () => {
  expect(codes("a\r\nb\r\n")).toEqual(["Windows line endings"]);
  expect(codes("a\r\nb\nc")).toEqual(["U+000D"]);
  expect(codes("a\rb\r\n")).toEqual(["U+000D", "Windows line endings"]);
});
