import { expect, test } from "vitest";
import { changes, diff } from "./diff";

test("shows only what changed", () => {
  expect(diff("a\nb\nc", "a\nx\nc\nd").map((l) => l.sign + l.text)).toEqual([" a", "-b", "+x", " c", "+d"]);
  expect(diff("", "ny").map((l) => l.sign + l.text)).toEqual(["+ny"]);
});

test("a new file is all plus, other tools have no change", () => {
  expect(changes("Write", { content: "a\nb\n" })).toHaveLength(2);
  expect(changes("Bash", {})).toBeNull();
});
