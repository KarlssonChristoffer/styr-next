import { expect, test } from "vitest";
import { take, type Talk } from "./talk";
import type { TextItem, Thread } from "./types";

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

const more = (rev: number, t: string, thread = "a") => ({ t: "more", thread, rev, id: 1, text: t }) as const;

test("a late or repeated message never applies twice or rolls anything back", () => {
  const talk: Talk = { rev: 1, items: [text(1, "a"), text(2, "b")] };
  const news = [
    more(2, "1"),
    { t: "drop", thread: "a", rev: 3, id: 2 },
    { t: "item", thread: "a", rev: 4, item: text(3, "c") },
  ] as const;
  for (const n of news) expect(take(talk, n)).toBe("ok");
  const after = structuredClone(talk);
  for (const n of [...news].reverse()) expect(take(talk, n)).toBe("old");
  expect(take(talk, { t: "item", thread: "a", rev: 2, item: text(2, "stale") })).toBe("old");
  expect(talk).toEqual(after);
});

test("after a gap nothing applies until the missing message has come", () => {
  const talk: Talk = { rev: 1, items: [text(1, "a")] };
  expect(take(talk, more(3, "c"))).toBe("gap");
  expect(take(talk, { t: "drop", thread: "a", rev: 4, id: 1 })).toBe("gap");
  expect(talk).toEqual({ rev: 1, items: [text(1, "a")] });
  expect(take(talk, more(2, "b"))).toBe("ok");
  expect(take(talk, more(3, "c"))).toBe("ok");
  expect(talk).toEqual({ rev: 3, items: [text(1, "abc")] });
});

test("a message about the thread itself uses up its number and leaves the items alone", () => {
  const talk: Talk = { rev: 1, items: [text(1, "a")] };
  expect(take(talk, { t: "thread", thread: "a", rev: 2, data: {} as Thread })).toBe("ok");
  expect(take(talk, more(3, "b"))).toBe("ok");
  expect(talk).toEqual({ rev: 3, items: [text(1, "ab")] });
});

test("a snapshot read again takes only what came after it", () => {
  // Waiting messages 2–5 arrived while the thread was read; the snapshot already holds 2 and 3.
  const talk: Talk = { rev: 3, items: [text(1, "abc")] };
  const answers = [more(2, "b"), more(3, "c"), more(4, "d"), more(5, "e")].map((n) => take(talk, n));
  expect(answers).toEqual(["old", "old", "ok", "ok"]);
  expect(talk).toEqual({ rev: 5, items: [text(1, "abcde")] });
});

test("a snapshot older than the waiting messages reports a gap for each and stays as read", () => {
  const talk: Talk = { rev: 2, items: [text(1, "ab")] };
  expect([more(4, "d"), more(5, "e")].map((n) => take(talk, n))).toEqual(["gap", "gap"]);
  expect(talk).toEqual({ rev: 2, items: [text(1, "ab")] });
});

test("threads count on their own, even with the same numbers and ids", () => {
  const a: Talk = { rev: 1, items: [text(1, "a")] };
  const b: Talk = { rev: 7, items: [text(1, "b")] };
  expect(take(a, more(2, "1"))).toBe("ok");
  expect(take(b, more(8, "2", "b"))).toBe("ok");
  expect(take(a, more(3, "3"))).toBe("ok");
  expect(take(b, { t: "drop", thread: "b", rev: 9, id: 1 })).toBe("ok");
  expect(a).toEqual({ rev: 3, items: [text(1, "a13")] });
  expect(b).toEqual({ rev: 9, items: [] });
});
