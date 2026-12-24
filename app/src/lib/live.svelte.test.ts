import { expect, test } from "vitest";
import { live } from "./live.svelte";
import { take, type Talk } from "./talk";
import type { Item, TextItem } from "./types";

const text = (id: number, said: string, done = true): TextItem => ({ id, ts: 0, kind: "text", text: said, done });

/** Lets Svelte run what a change set off. */
const drawn = () => new Promise((ok) => setTimeout(ok));

/** An item that counts how often its fields are read, as a stand-in for a row in a long thread. */
function counted(id: number, reads: { n: number }): Item {
  return new Proxy(text(id, "old"), { get: (item, key) => (reads.n++, Reflect.get(item, key)) });
}

test("a new word touches only the reply it belongs to, however long the thread is", async () => {
  const touched = async (length: number) => {
    const reads = { n: 0 };
    const talk = live({ rev: 0, items: [...Array.from({ length }, (_, i) => counted(i + 1, reads)), text(length + 1, "a", false)] });
    let whole = 0;
    const words: string[] = [];
    const stop = $effect.root(() => {
      // As the transcript: one part goes through the history, another shows the reply.
      $effect(() => { for (const i of talk.items) void i.kind; whole++; });
      $effect(() => { words.push((talk.items.at(-1) as TextItem).text); });
    });
    await drawn();
    reads.n = 0;
    for (const [i, word] of ["b", "c", "d"].entries()) {
      expect(take(talk, { t: "more", thread: "a", rev: i + 1, id: length + 1, text: word })).toBe("ok");
      await drawn();
    }
    stop();
    expect(words).toEqual(["a", "ab", "abc", "abcd"]);
    expect(whole).toBe(1);
    return reads.n;
  };
  expect(await touched(10)).toBe(0);
  expect(await touched(10_000)).toBe(0);
});

test("only a reply still being written has reactive fields", () => {
  const [old, tool] = [text(1, "old"), { id: 2, ts: 0, kind: "tool", tool_id: "t", name: "Bash", input: { command: "ls" } } as Item];
  const talk = live({ rev: 0, items: [old, tool, text(3, "new", false)] });
  // Svelte would hand out a stand-in for each object it follows, and follow every field that is read.
  expect(talk.items[0]).toBe(old);
  expect(talk.items[1]).toBe(tool);
  const another = text(4, "whole");
  take(talk, { t: "item", thread: "a", rev: 1, item: another });
  expect(talk.items[3]).toBe(another);
});

test("every change to the list is seen, and a reply that begins later grows too", async () => {
  const talk: Talk = live({ rev: 0, items: [text(1, "one")] });
  const seen: string[] = [];
  const stop = $effect.root(() => { $effect(() => { seen.push(talk.items.map((i) => (i as TextItem).text).join()); }); });
  await drawn();
  const say = async (news: object) => { take(talk, { thread: "a", rev: talk.rev + 1, ...news } as Parameters<typeof take>[1]); await drawn(); };
  await say({ t: "item", item: text(2, "tw", false) });
  await say({ t: "more", id: 2, text: "o" });
  await say({ t: "item", item: text(2, "two!") });
  await say({ t: "item", item: text(1, "ONE") });
  await say({ t: "drop", id: 1 });
  stop();
  expect(seen).toEqual(["one", "one,tw", "one,two", "one,two!", "ONE,two!", "two!"]);
  expect(talk).toEqual({ rev: 5, items: [text(2, "two!")] });
});
