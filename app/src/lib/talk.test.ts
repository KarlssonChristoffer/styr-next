import { expect, test } from "vitest";
import { take, type Talk } from "./talk";
import type { TextItem } from "./types";

const text = (id: number, text: string): TextItem => ({ id, ts: 0, kind: "text", text, done: false });

test("text grows, and an item replaces itself", () => {
  const talk: Talk = { rev: 3, items: [text(1, "He")] };
  expect(take(talk, { t: "more", thread: "a", rev: 4, id: 1, text: "j" })).toBe("ok");
  expect(take(talk, { t: "item", thread: "a", rev: 5, item: text(2, "x") })).toBe("ok");
  expect(take(talk, { t: "item", thread: "a", rev: 6, item: { ...text(1, "Hej!"), done: true } })).toBe("ok");
  expect(talk.items.map((i) => (i as TextItem).text)).toEqual(["Hej!", "x"]);
});

test("a message that moved or was taken back disappears from its old place", () => {
  const talk: Talk = { rev: 1, items: [text(1, "a"), text(2, "b")] };
  expect(take(talk, { t: "drop", thread: "a", rev: 2, id: 1 })).toBe("ok");
  expect(talk.items.map((i) => i.id)).toEqual([2]);
});

test("what was already read changes nothing, and a missing message is noticed", () => {
  const talk: Talk = { rev: 3, items: [text(1, "Hej")] };
  expect(take(talk, { t: "more", thread: "a", rev: 3, id: 1, text: "j" })).toBe("old");
  expect(take(talk, { t: "more", thread: "a", rev: 5, id: 1, text: "!" })).toBe("gap");
  expect(talk).toEqual({ rev: 3, items: [text(1, "Hej")] });
});
