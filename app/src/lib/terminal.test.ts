import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";

const conversation = "11111111-1111-4111-8111-111111111111";
let calls: { path: string; body: any }[];
let state: Record<string, unknown>;
let unchecked: string;

function memoryStore() {
  const values: Record<string, string> = {};
  return Object.assign(values, {
    setItem(key: string, value: string) { values[key] = value; },
    removeItem(key: string) { delete values[key]; },
    getItem(key: string) { return values[key] ?? null; },
  });
}
beforeEach(() => {
  calls = [];
  unchecked = "terminal";
  state = { threads: [], folders: [], claude: true, decision_ids: 1, terminal: 1 };
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => boolean) => commit() } });
  vi.stubGlobal("localStorage", memoryStore());
  vi.stubGlobal("sessionStorage", memoryStore());
  vi.stubGlobal("window", { setTimeout: () => 0 });
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit) => {
    const { pathname } = new URL(url);
    calls.push({ path: pathname, body: init.body ? JSON.parse(String(init.body)) : null });
    if (pathname === "/api/state") return Response.json(state);
    if (["/again", "/send", "/terminal"].some(p => pathname.endsWith(p))) return Response.json({ error: "could not check", unchecked }, { status: 400 });
    return Response.json({ error: "stop here" }, { status: 400 });
  }));
});
afterEach(() => vi.unstubAllGlobals());

async function boot() {
  vi.resetModules();
  const drafts = await duringTest(import("./drafts.svelte"));
  await duringTest(drafts.openDrafts(crypto.randomUUID()));
  const { styr } = await duringTest(import("./styr.svelte"));
  await styr.load();
  calls = [];
  return styr;
}

test("an earlier conversation is asked for on an address an older server does not have", async () => {
  const styr = await boot();
  await styr.create("/tmp/x", "go on", [], null, null, false, conversation);
  await styr.create("/tmp/x", "new", [], null, null, false);
  expect(calls.map(c => [c.path, c.body.conversation])).toEqual([["/api/conversations", conversation], ["/api/threads", undefined]]);
});

test("the same words to another conversation are another message", async () => {
  const styr = await boot();
  for (const id of [conversation, conversation, conversation.replaceAll("1", "2")]) await styr.create("/tmp/x", "go on", [], null, null, false, id);
  const [a, b, c] = calls.map(c => c.body.uuid);
  expect(b).toBe(a);
  expect(c).not.toBe(a);
});

test("an older server is never asked about terminals", async () => {
  delete state.terminal;
  const styr = await boot();
  expect(styr.canMove).toBe(false);
  expect(await styr.earlier("/tmp/x")).toEqual({ conversations: [], more: false });
  expect(calls).toEqual([]);
});

test("only the user can say that a terminal is closed", async () => {
  const styr = await boot();
  await styr.again("t", "one");
  expect(styr.unchecked.one).toBe("terminal");
  await styr.again("t", "one", false, true);
  await styr.create("/tmp/x", "new", [], null, null, false);
  expect(calls.map(c => c.body.closed)).toEqual([undefined, true, undefined]);
  expect(Object.keys(styr.unchecked)).toEqual(["one"]);
});

test("the user can say that an agent on another computer has ended", async () => {
  unchecked = "agent";
  const styr = await boot();
  await styr.again("t", "one");
  expect(styr.unchecked.one).toBe("agent");
  await expect(styr.terminal("t")).rejects.toMatchObject({ unchecked: "agent" });
  await styr.terminal("t", true).catch(() => {});
  expect(calls.slice(1).map(c => c.body)).toEqual([{}, { closed: true }]);
  unchecked = "something newer";
  await styr.again("t", "two");
  expect(styr.unchecked.two).toBeUndefined();
});
