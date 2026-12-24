import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import type { AskItem, Item } from "./types";

// The user can answer the first of several questions in their own words. Those words must outlive a reload and a stop.
const token = "test-server";
const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
const key = `thread-draft:${Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("")}:a`;
let full: boolean;

function store() {
  const values: Record<string, string> = {};
  return Object.assign(values, {
    setItem(name: string, value: string) {
      if (full) throw new Error("QuotaExceededError");
      values[name] = value;
    },
    removeItem(name: string) { delete values[name]; },
    getItem(name: string) { return values[name] ?? null; },
  });
}
beforeEach(() => {
  full = false;
  vi.stubGlobal("localStorage", store());
  vi.stubGlobal("sessionStorage", store());
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => unknown) => commit() } });
});
afterEach(() => vi.unstubAllGlobals());

/** A window that opens, or the same one after a reload. */
async function open() {
  vi.resetModules();
  const d = await duringTest(import("./drafts.svelte"));
  await duringTest(d.openDrafts(token));
  const box = { text: d.drafts.a ?? "" };
  d.receiveDraft("a", text => (box.text = text));
  const say = async (question: string, text: string, given: Record<string, string> = {}, own: string[] = []) => {
    await d.keep("a", text);
    return d.claimDraft("a", { text, images: [] }, () => true, () =>
      d.claimAnswer("a", { request: "r", given: { ...given, [question]: text }, own: [...own, question] }));
  };
  return { d, box, say };
}
const ask = (status: AskItem["status"], answers?: Record<string, string>) =>
  [{ id: 1, ts: 1, kind: "ask", request: "r", what: "question", status, answer: answers ? { choice: "allow", message: null, answers } : null }] as unknown as Item[];

test("an answer replaces its draft in one write and is there after a reload", async () => {
  const { d, say } = await open();
  await d.keep("a", "my words");
  const writes = vi.spyOn(localStorage, "setItem");
  expect(await say("one", "my words")).toBe(true);
  expect(writes).toHaveBeenCalledTimes(1);
  expect(d.drafts.a).toBeUndefined();

  const after = await open();
  expect(after.d.answersTo("a", "r")).toEqual({ request: "r", given: { one: "my words" }, own: ["one"] });
  expect(after.box.text).toBe("");
  expect(await after.d.settleAnswers("a", ask("open"), true)).toBe(true);
  expect(after.d.answersTo("a", "r")).toBeDefined();
});

test("a full store leaves the draft and the earlier answers alone", async () => {
  const { d, say } = await open();
  await say("one", "first words");
  await d.keep("a", "second words");
  const before = localStorage.getItem(key);
  full = true;
  expect(await d.claimDraft("a", { text: "second words", images: [] }, () => true, () =>
    d.claimAnswer("a", { request: "r", given: { one: "first words", two: "second words" }, own: ["one", "two"] }))).toBe(false);
  expect(localStorage.getItem(key)).toBe(before);
  expect(d.drafts.a).toBe("second words");
  expect(d.answersTo("a", "r")!.own).toEqual(["one"]);
});

test.each([
  ["a stop", ask("denied"), false], ["another window's answer", ask("answered", { one: "Yes" }), false], ["a history without the request", [], true],
] as const)("%s gives only the user's own words back, once, before what is in the box", async (_, items, whole) => {
  const { d, box, say } = await open();
  await say("one", "my words");
  await d.keepAnswer("a", { request: "r", given: { one: "my words", two: "Yes" }, own: ["one"] });
  await d.keep("a", "a new draft");
  expect(await d.settleAnswers("a", [...items], whole)).toBe(true);
  expect(await d.settleAnswers("a", [...items], whole)).toBe(true);
  expect(box.text).toBe("my words\na new draft");
  const after = await open();
  expect(after.box.text).toBe("my words\na new draft");
  expect(after.d.answersTo("a", "r")).toBeUndefined();
});

test("words the thread shows with the request do not come back", async () => {
  const { d, box, say } = await open();
  await say("one", "my words");
  expect(await d.settleAnswers("a", ask("gone", { one: "my words" }))).toBe(true);
  expect(box.text).toBe("");
  expect(localStorage.getItem(key)).toBeNull();
});

test("a last answer that was not taken comes back, and the one before it stays", async () => {
  const { d, box, say } = await open();
  await say("one", "first");
  await say("two", "second", { one: "first" }, ["one"]);
  expect(await d.returnAnswer("a", "r", "two")).toBe(true);
  expect(await d.returnAnswer("a", "r", "two")).toBe(true);
  expect(box.text).toBe("second");
  expect(d.answersTo("a", "r")).toEqual({ request: "r", given: { one: "first" }, own: ["one"] });
});

test("words that cannot be given back yet stay saved", async () => {
  const { d, box, say } = await open();
  await say("one", "my words");
  localStorage.setItem(key, localStorage.getItem(key)!.replace('"text":""', '"text":"another window"'));
  expect(await d.settleAnswers("a", ask("denied"))).toBe(false);
  expect(box.text).toBe("");
  const after = await open();
  expect(await after.d.settleAnswers("a", ask("denied"))).toBe(true);
  expect(after.box.text).toBe("my words\nanother window");
});

test("words that could not be sent or saved come back once when the question closes", async () => {
  const { d, box, say } = await open();
  await say("one", "first");
  await say("two", "second", { one: "first" }, ["one"]);
  full = true;
  // As the card and the message box do when the send fails.
  if (!await d.returnAnswer("a", "r", "two")) await d.returnDraft("a", "second", []);
  expect(box.text).toBe("second");
  expect(d.isUnsaved("a")).toBe(true);
  expect(await d.settleAnswers("a", ask("denied"))).toBe(false);
  full = false;
  expect(await d.settleAnswers("a", ask("denied"))).toBe(true);
  expect(box.text).toBe("first\nsecond");
  expect((await open()).box.text).toBe("first\nsecond");
});

test("words that could not be saved come back once after a reload", async () => {
  const { d, say } = await open();
  await say("one", "my words");
  const local = localStorage as unknown as { setItem: (name: string, value: string) => void };
  const setItem = local.setItem;
  local.setItem = () => { throw new Error("QuotaExceededError"); };
  if (!await d.returnAnswer("a", "r", "one")) await d.returnDraft("a", "my words", []);
  d.checkpointDrafts();
  local.setItem = setItem;
  const after = await open();
  await after.d.settleAnswers("a", ask("denied"));
  expect(after.d.drafts.a).toBe("my words");
  expect(after.d.answersTo("a", "r")).toBeUndefined();
});

test("a window opened partway can send after another window finishes the questions", async () => {
  const a = await open();
  await a.say("one", "my words");
  const b = await open();
  // The other window goes on, and the server confirms everything.
  await a.d.keepAnswer("a", { request: "r", given: { one: "my words", two: "Yes" }, own: ["one"] });
  expect(b.d.draftChanged("a")).toBe(false);
  await a.d.settleAnswers("a", ask("answered", { one: "my words", two: "Yes" }));
  expect(b.d.draftChanged("a")).toBe(false);
  expect(b.d.answersTo("a", "r")).toBeUndefined();
  await b.d.keep("a", "next");
  expect(await b.d.claimDraft("a", { text: "next", images: [] }, () => true, () => true)).toBe(true);
  expect(b.box.text).toBe("");
});

test("a draft changed in another window still stops this one, also beside answers", async () => {
  const a = await open();
  await a.say("one", "my words");
  const b = await open();
  await a.d.keep("a", "a draft in the first window");
  expect(b.d.draftChanged("a")).toBe(true);
  expect(await b.d.keep("a", "another")).toBe(false);
  expect(b.d.answersTo("a", "r")).toBeDefined();
});

test("a choice made before the other window's answer shows is refused, and nothing is lost", async () => {
  const a = await open();
  const b = await open();
  const seen = b.d.changesTo("a");
  await a.say("one", "words from a");
  // This window still shows the first question.
  expect(await b.d.keepAnswer("a", { request: "r", given: { one: "Yes" }, own: [] }, seen)).toBe(false);
  expect(b.d.answersTo("a", "r")!.given).toEqual({ one: "words from a" });
  await b.d.keep("a", "words from b");
  expect(await b.d.claimDraft("a", { text: "words from b", images: [] }, () => true, () =>
    b.d.claimAnswer("a", { request: "r", given: { one: "words from b" }, own: ["one"] }, seen))).toBe(false);
  expect(b.d.drafts.a).toBe("words from b");
  const after = await open();
  await after.d.settleAnswers("a", ask("denied"));
  expect(after.d.drafts.a).toBe("words from a\nwords from b");
});

test("an option is shared also beside another window's draft, and words taken back go into that draft", async () => {
  const a = await open();
  await a.say("one", "my words");
  const b = await open();
  await a.d.keep("a", "a draft in the first window");
  expect(await b.d.keepAnswer("a", { request: "r", given: { one: "my words", two: "Yes" }, own: ["one"] })).toBe(true);
  expect(b.d.draftChanged("a")).toBe(true);
  expect(a.d.draftChanged("a")).toBe(false);
  expect(a.d.answersTo("a", "r")!.given).toEqual({ one: "my words", two: "Yes" });
  await b.d.returnAnswer("a", "r", "one");
  const after = await open();
  expect(after.d.answersTo("a", "r")!.given).toEqual({ two: "Yes" });
  expect(after.box.text).toBe("my words\na draft in the first window");
});

test("words that came back leave the box again when the server turns out to have them", async () => {
  for (const [shown, left] of [["my words", "more"], ["Yes", "my words\nmore"]]) {
    localStorage.removeItem(key);
    const { d, box } = await open();
    await d.keep("a", "my words");
    await d.claimDraft("a", { text: "my words", images: [] }, () => true, () =>
      d.claimAnswer("a", { request: "r", given: { one: "my words" }, own: ["one"], sent: "one" }));
    await d.returnAnswer("a", "r", "one");
    expect(box.text).toBe("my words");
    await d.keep("a", "my words\nmore");
    await d.settleAnswers("a", ask("answered", { one: shown }));
    expect(d.drafts.a).toBe(left);
    expect((await open()).box.text).toBe(left);
  }
});

test("Change in a window that has not seen the set go off takes nothing back", async () => {
  const a = await open();
  await a.say("one", "words one");
  const b = await open();
  // The first window sends the whole set. This one still shows the second question, with Change beside the first.
  expect(await a.d.keepAnswer("a", { request: "r", given: { one: "words one", two: "Yes" }, own: ["one"], sent: "two", attempt: "x" })).toBe(true);
  await b.d.returnAnswer("a", "r", "one");
  expect(b.box.text).toBe("");
  expect(b.d.answersTo("a", "r")!.sent).toBe("two");
  await b.d.settleAnswers("a", ask("answered", { one: "words one", two: "Yes" }));
  expect((await open()).box.text).toBe("");
});
