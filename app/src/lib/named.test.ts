import { expect, test } from "vitest";
import { named, size, words } from "./named";

test("a name can end with the line it is about", () => {
  expect(named("src/main.rs")).toEqual({ name: "src/main.rs" });
  expect(named("src/main.rs:42")).toEqual({ name: "src/main.rs", line: 42 });
  expect(named("src/main.rs:42:7")).toEqual({ name: "src/main.rs", line: 42 });
  expect(named("src/main.rs:42-50")).toEqual({ name: "src/main.rs", line: 42 });
  expect(named("src/main.rs#L42")).toEqual({ name: "src/main.rs", line: 42 });
  expect(named("src/main.rs#L42-L50")).toEqual({ name: "src/main.rs", line: 42 });
  expect(named("C:\\dev\\styr\\src\\main.rs:42")).toEqual({ name: "C:\\dev\\styr\\src\\main.rs", line: 42 });
  expect(named(" docs/a plan.md ")).toEqual({ name: "docs/a plan.md" });
  expect(named("Makefile")).toEqual({ name: "Makefile" });
  expect(named(".env")).toEqual({ name: ".env" });
});

test("what cannot be a file is never asked about", () => {
  for (const no of ["", "npm test", "const", "https://example.com/a.md", "a\nb.md", ":42", "x".repeat(2000) + ".md"]) expect(named(no), no).toBeNull();
});

test("names are found among ordinary words", () => {
  const found = (text: string) => words(text).map((w) => [text.slice(w.from, w.to), w.name, w.line]);
  expect(found("I wrote docs/plan.md, and changed src/main.rs:42.")).toEqual([
    ["docs/plan.md", "docs/plan.md", undefined],
    ["src/main.rs:42", "src/main.rs", 42],
  ]);
  expect(found("See (README.md) or “notes.txt”!")).toEqual([["README.md", "README.md", undefined], ["notes.txt", "notes.txt", undefined]]);
  expect(found("Done. It took 3.5 s, i.e. nothing. See https://example.com/a.md")).toEqual([]);
  expect(found("Smörgås i mat/smörgås.txt")).toEqual([["mat/smörgås.txt", "mat/smörgås.txt", undefined]]);
});

test("a long text is searched in no time", () => {
  const since = performance.now();
  words("a.".repeat(200_000));
  words("/".repeat(400_000));
  words(":1".repeat(200_000));
  expect(performance.now() - since).toBeLessThan(1000);
});

test("sizes read as people say them", () => {
  expect([0, 1, 999, 1000, 12_345, 3_000_000].map(size)).toEqual(["0 bytes", "1 byte", "999 bytes", "1 kB", "12 kB", "3 MB"]);
});
