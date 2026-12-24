import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import type { Item, News } from "./types";

vi.mock("./native", () => ({ server: async () => ({ port: 1, token: "test-server" }), notify: async () => {} }));

/** The line to the server. The test decides when it opens, speaks and breaks. */
class Line {
  static all: Line[] = [];
  onopen = () => {};
  onmessage = (_: { data: string }) => {};
  onclose = () => {};
  close = vi.fn();
  send = vi.fn();
  constructor() {
    Line.all.push(this);
  }
  say(news: News) {
    this.onmessage({ data: JSON.stringify(news) });
  }
}

interface Asked {
  uuid?: string;
  path: string;
  reply(body: object): Promise<void>;
  fail(): Promise<void>;
}
let asked: Asked[];
let frames: Map<number, () => void>;

/** Everything already answered has had its effects. No time passes. */
const settle = async () => void (await vi.advanceTimersByTimeAsync(0));
const asks = (path: string) => asked.filter((a) => a.path === path);
const history = (id = "a") => asks(`/api/threads/${id}`);
const states = () => asks("/api/state");

beforeEach(() => {
  vi.useFakeTimers();
  vi.resetModules();
  Line.all = [];
  asked = [];
  frames = new Map();
  const values: Record<string, string> = {};
  vi.stubGlobal("localStorage", Object.assign(values, {
    setItem(key: string, value: string) { values[key] = value; },
    removeItem(key: string) { delete values[key]; },
    getItem(key: string) { return values[key] ?? null; },
  }));
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => boolean) => commit() } });
  vi.stubGlobal("window", { setTimeout: () => 0 });
  vi.stubGlobal("WebSocket", Line);
  let frame = 0;
  vi.stubGlobal("requestAnimationFrame", (draw: () => void) => (frames.set(++frame, draw), frame));
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  // Answers come only from the test, in the order it chooses.
  vi.stubGlobal("fetch", (url: string, init?: RequestInit) => new Promise((resolve, reject) => asked.push({
    uuid: init?.body ? JSON.parse(String(init.body)).uuid : undefined,
    path: url.replace("http://127.0.0.1:1", ""),
    reply: (body) => (resolve({ ok: true, status: 200, json: async () => body }), settle()),
    fail: () => (reject(new Error("broken")), settle()),
  })));
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const state = (title: string, ids = ["a"]) => ({
  threads: ids.map((id) => ({ id, title, state: "idle", updated: 1, unread: false, archived: false })), folders: [title], limit: null, claude: true, decision_ids: 1,
});
const note = (id: number, text = "x"): Item => ({ id, ts: 0, kind: "note", text });
const permission = (id: number): Item => ({
  id, ts: 0, kind: "ask", request: "r", tool_id: null, what: "permission", tool: "Bash", input: {}, rules: [], reason: null, status: "open", answer: null,
});
const item = (rev: number, item: Item, thread = "a"): News => ({ t: "item", thread, rev, item });

async function start() {
  const { styr } = await duringTest(import("./styr.svelte"));
  await duringTest(styr.start());
  Line.all[0].say({ t: "hello" });
  await states()[0].reply(state("first", ["a", "b"]));
  return styr;
}
/** Thread a is open and its history has arrived. */
async function opened(rev: number, items: Item[]) {
  const styr = await start();
  styr.open("a");
  await history()[0].reply({ rev, items });
  expect(styr.talks.a.rev).toBe(rev);
  return styr;
}
const hangUp = () => Line.all.at(-1)!.onclose();
async function dial() {
  const before = Line.all.length;
  await vi.advanceTimersByTimeAsync(4000);
  expect(Line.all).toHaveLength(before + 1);
  return Line.all.at(-1)!;
}

test("reconnecting reads the open thread again while its old read is unanswered", async () => {
  const styr = await start();
  styr.open("a");
  hangUp();
  (await dial()).say({ t: "hello" });
  await states()[1].reply(state("second"));
  expect(history()).toHaveLength(2);
  await history()[1].reply({ rev: 7, items: [note(1), permission(2)] });
  expect(styr.talks.a.items).toEqual([note(1), permission(2)]);
});

test("late old history cannot hide a new permission after the revisions started over", async () => {
  const styr = await start();
  styr.open("a");
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  await states()[1].reply(state("second"));
  await history()[1]?.reply({ rev: 1, items: [note(1)] });
  line.say(item(2, permission(2)));
  // The old server counted much further. Taking its answer in would make every new message look old.
  await history()[0].reply({ rev: 50, items: [note(1)] });
  expect(styr.talks.a).toEqual({ rev: 2, items: [note(1), permission(2)] });
  line.say(item(3, note(3)));
  expect(styr.talks.a.rev).toBe(3);
});

test.each(["answer", "failure"])("a stale %s does not end the newer read or speak for it", async (how) => {
  const styr = await start();
  styr.open("a");
  // A gap in the old line's messages must not ask for anything on the new one.
  Line.all[0].say(item(90, note(9)));
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  await states()[1].reply(state("second"));
  expect(history()).toHaveLength(2);
  await (how === "answer" ? history()[0].reply({ rev: 50, items: [note(8)] }) : history()[0].fail());
  expect(styr.toast).toBeNull();
  expect(styr.talks.a).toBeUndefined();
  // Still being read, so this waits for the answer instead of asking again.
  line.say(item(3, permission(2)));
  styr.open("a");
  expect(history()).toHaveLength(2);
  await history()[1].reply({ rev: 2, items: [note(1)] });
  expect(styr.talks.a).toEqual({ rev: 3, items: [note(1), permission(2)] });
  expect(history()).toHaveLength(2);
});

test("a state asked for before the disconnect does not open the line before hello", async () => {
  const { styr } = await duringTest(import("./styr.svelte"));
  await duringTest(styr.start());
  Line.all[0].say({ t: "hello" });
  hangUp();
  await states()[0].reply(state("old"));
  expect(styr.link).toBe("lost");
  expect(styr.threads).toEqual({});
  const line = await dial();
  line.say({ t: "hello" });
  line.say({ t: "limit", data: "newest" });
  // Nothing is taken in until this line's own state is here, or that state would overwrite it.
  expect(styr.limit).toBeNull();
  await states()[1].reply(state("new"));
  expect(styr.link).toBe("on");
  expect(styr.threads.a.title).toBe("new");
  expect(styr.limit).toBe("newest");
});

test.each(["before", "after"])("an older state answered %s the new one changes nothing", async (when) => {
  const { styr } = await duringTest(import("./styr.svelte"));
  await duringTest(styr.start());
  Line.all[0].say({ t: "hello" });
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  if (when === "before") {
    await states()[0].reply(state("old"));
    expect(styr.link).toBe("lost");
    expect(styr.threads).toEqual({});
  }
  await states()[1].reply(state("new"));
  line.say({ t: "limit", data: "newest" });
  if (when === "after") await states()[0].reply(state("old"));
  expect(styr.threads.a.title).toBe("new");
  expect(styr.folders).toEqual(["new"]);
  expect(styr.limit).toBe("newest");
  expect(line.close).not.toHaveBeenCalled();
});

test("history asked for while away is asked for again after hello", async () => {
  const styr = await start();
  hangUp();
  styr.open("a");
  expect(history()).toHaveLength(1);
  (await dial()).say({ t: "hello" });
  await states()[1].reply(state("second"));
  // The first answer may predate the line, and nobody would tell about what came in between.
  await history()[0].reply({ rev: 5, items: [note(1)] });
  expect(history()).toHaveLength(2);
  await history()[1].reply({ rev: 6, items: [note(1), permission(2)] });
  expect(styr.talks.a.items).toContainEqual(permission(2));
});

test("text waiting to be drawn when the line broke is not added to the new history", async () => {
  const text = (said: string): Item => ({ id: 1, ts: 0, kind: "text", text: said, done: false });
  const styr = await opened(5, [text("old")]);
  Line.all[0].say({ t: "more", thread: "a", rev: 6, id: 1, text: " tail" });
  hangUp();
  (await dial()).say({ t: "hello" });
  await states()[1].reply(state("second"));
  await history()[1].reply({ rev: 5, items: [text("new")] });
  for (const draw of [...frames.values()]) draw();
  expect(styr.talks.a).toEqual({ rev: 5, items: [text("new")] });
});

test("the window follows only a reply being written, also after a reconnect", async () => {
  const old = note(1), writing: Item = { id: 2, ts: 0, kind: "text", text: "a", done: false };
  const styr = await opened(50, [old, writing]);
  // Svelte would hand out a stand-in for each item it follows. In a long thread that costs more than anything else.
  expect(styr.talks.a.items[0]).toBe(old);
  expect(styr.talks.a.items[1]).not.toBe(writing);
  hangUp();
  (await dial()).say({ t: "hello" });
  await states()[1].reply(state("second"));
  expect(styr.talks.a.rev).toBe(-1);
  expect(styr.talks.a.items[0]).toBe(old);
});

test("kept history never takes in the new line's messages, even when it could not be read again", async () => {
  const styr = await opened(50, [note(1)]);
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  await states()[1].reply(state("second"));
  await history()[1].fail();
  expect(styr.talks.a.items).toEqual([note(1)]);
  line.say(item(2, permission(2)));
  expect(history()).toHaveLength(3);
  await history()[2].reply({ rev: 2, items: [note(1), permission(2)] });
  expect(styr.talks.a).toEqual({ rev: 2, items: [note(1), permission(2)] });
});

const firstRow = (): Item => ({
  kind: "user", id: 1, ts: 1, uuid: asks("/api/threads")[0].uuid!, text: "first", images: [], status: "read",
});

test("a thread created across a reconnect still gets its history", async () => {
  const styr = await start();
  const created = styr.create("/tmp/example", "first", [], null, null);
  await vi.waitFor(() => expect(asks("/api/threads")).toHaveLength(1));
  await asks("/api/threads")[0].reply({ id: "c" });
  hangUp();
  (await dial()).say({ t: "hello" });
  await states()[1].reply(state("second", ["a", "c"]));
  await history("c")[0].reply({ rev: 1, items: [note(1)] });
  expect(history("c")).toHaveLength(2);
  await history("c")[1].reply({ rev: 2, items: [firstRow(), permission(2)] });
  expect(await created).toBe(true);
  expect(styr.current).toBe("c");
  expect(styr.talks.c.items).toEqual([firstRow(), permission(2)]);
});

test("a reread planned on the old line is not made on the new one", async () => {
  const styr = await opened(1, [note(1)]);
  const sends = () => asks("/api/threads/a/send");
  styr.send("a", "hello", []);
  await sends()[0].fail();
  Line.all[0].say(item(9, note(9)));
  // The receipt comes during a read, so another one is planned after it.
  void styr.deliver("a", styr.outbox.a[0].uuid);
  await sends()[1].reply({});
  hangUp();
  (await dial()).say({ t: "hello" });
  await states()[1].reply(state("second"));
  expect(history()).toHaveLength(3);
  await history()[2].reply({ rev: 1, items: [note(1)] });
  expect(history()).toHaveLength(3);
});

test("a new thread whose history was dropped by the state answer is read again", async () => {
  const styr = await start();
  let release!: () => void;
  const gate = new Promise<void>((done) => (release = done));
  hangUp();
  (await dial()).say({ t: "hello" });
  const created = styr.create("/tmp/example", "first", [], null, null);
  await vi.waitFor(() => expect(asks("/api/threads")).toHaveLength(1));
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => boolean) => (await gate, commit()) } });
  await asks("/api/threads")[0].reply({ id: "c" });
  await history("c")[0].reply({ rev: 1, items: [firstRow()] });
  // The thread is not the open one yet, so the state leaves its history out.
  await states()[1].reply(state("second", ["a", "c"]));
  release();
  expect(await created).toBe(true);
  expect(history("c")).toHaveLength(2);
});

test("creating a thread does not add reads after a second gap", async () => {
  const styr = await start();
  const created = styr.create("/tmp/example", "first", [], null, null);
  await vi.waitFor(() => expect(asks("/api/threads")).toHaveLength(1));
  await asks("/api/threads")[0].reply({ id: "c" });
  Line.all[0].say(item(5, note(5), "c"));
  await history("c")[0].reply({ rev: 1, items: [] });
  Line.all[0].say(item(9, note(9), "c"));
  await history("c")[1].reply({ rev: 5, items: [] });
  expect(await created).toBe(false);
  expect(styr.toast?.text).toContain("could not confirm");
  expect(styr.toast?.text).toContain("out of sync");
  expect(history("c")).toHaveLength(2);
});

test("a saved withdrawal is settled by the new history, not by a stale one", async () => {
  const styr = await start();
  const d = await duringTest(import("./drafts.svelte"));
  await d.prepareWithdrawal("a", { uuid: "u", text: "mine", images: [] });
  const row = (id: number): Item => ({ id, ts: 0, kind: "user", uuid: "u", text: "mine", images: [], status: "queued" });
  styr.open("a");
  Line.all[0].say({ t: "drop", thread: "a", rev: 6, id: 1 });
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  await states()[1].reply(state("second"));
  // Missing here, but this history is stale: no receipt may be asked for because of it.
  await history()[0].reply({ rev: 5, items: [] });
  const receipts = () => asks("/api/threads/a/withdraw?uuid=u");
  expect(receipts()).toHaveLength(0);
  await history()[1].reply({ rev: 1, items: [row(1)] });
  expect(d.hasWithdrawals("a")).toBe(true);
  line.say({ t: "drop", thread: "a", rev: 2, id: 1 });
  expect(history()).toHaveLength(3);
  await history()[2].reply({ rev: 2, items: [] });
  expect(receipts()).toHaveLength(1);
  await receipts()[0].reply({ withdrawn: true });
  expect(d.hasWithdrawals("a")).toBe(false);
  expect(d.drafts.a).toBe("mine");
});

test("a failed reconnect cannot answer an old permission and retries stop until requested", async () => {
  const styr = await opened(50, [permission(1)]);
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  await states()[1].reply(state("second"));
  await history()[1].fail();
  void styr.answer("a", { request: "r", choice: "allow" });
  expect(asks("/api/threads/a/v1/answer")).toHaveLength(0);
  expect(styr.historyReady("a")).toBe(false);
  expect(styr.historyIssue.a).toBe("failed");
  line.say(item(2, note(2)));
  await history()[2].fail();
  for (let rev = 3; rev < 20; rev++) line.say(item(rev, note(rev)));
  await vi.advanceTimersByTimeAsync(5000);
  expect(history()).toHaveLength(3);
  void styr.retryHistory("a");
  void styr.retryHistory("a");
  expect(history()).toHaveLength(4);
  expect(styr.historyIssue.a).toBe("retrying");
  await history()[3].reply({ rev: 19, items: [note(2)] });
  expect(styr.historyIssue.a).toBeUndefined();
  expect(styr.historyReady("a")).toBe(true);
  expect(styr.talks.a.items).toEqual([note(2)]);
});

test("after a failed history read only the fresh permission can be answered", async () => {
  const styr = await opened(50, [permission(1)]);
  hangUp();
  const line = await dial();
  line.say({ t: "hello" });
  await states()[1].reply(state("second"));
  await history()[1].fail();
  void styr.retryHistory("a");
  await history()[2].reply({ rev: 1, items: [{ ...permission(2), request: "fresh" }] });
  void styr.answer("a", { request: "r", choice: "allow" });
  expect(asks("/api/threads/a/v1/answer")).toHaveLength(0);
  void styr.answer("a", { request: "fresh", choice: "deny" });
  expect(asks("/api/threads/a/v1/answer")).toHaveLength(1);
});
