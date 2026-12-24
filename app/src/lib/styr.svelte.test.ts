import { afterEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import { styr } from "./styr.svelte";
import { openDrafts } from "./drafts.svelte";
import { restore } from "./outbox";
import * as native from "./native";

vi.mock("./native", async (original) => ({ ...(await original<typeof native>()), notify: vi.fn(async () => {}) }));

afterEach(() => vi.unstubAllGlobals());

const answer = (ok: boolean, body: object = {}) => vi.fn(async () => ({ ok, status: ok ? 200 : 400, json: async () => body }));

test("the first message in a thread shows at once and is sent", async () => {
  restore("fixture");
  const fetch = vi.fn(() => new Promise<Response>(() => {}));
  vi.stubGlobal("fetch", fetch);
  styr.send("a", "hej", []);
  expect(styr.outbox.a.map((o) => o.text)).toEqual(["hej"]);
  await vi.waitFor(() => expect(fetch).toHaveBeenCalledOnce());
});

test("a message that did not get through stays, says why, and can be sent again as the same message", async () => {
  restore("fixture");
  vi.stubGlobal("fetch", answer(false, { error: "trasigt" }));
  styr.send("b", "hej", []);
  await vi.waitFor(() => expect(styr.outbox.b[0].error).toBe("trasigt"));
  const { uuid } = styr.outbox.b[0];
  const saved = "server-outgoing:fixture:" + uuid;
  expect(JSON.parse(localStorage.getItem(saved)!).message.text).toBe("hej");
  const again = answer(true, { rev: 1, items: [{ id: 1, kind: "user", uuid, text: "hej", images: [] }] });
  vi.stubGlobal("fetch", again);
  await styr.deliver("b", styr.outbox.b[0].uuid);
  expect(styr.outbox.b).toEqual([]);
  expect(localStorage.getItem(saved)).toBeNull();
  const sent = JSON.parse((again.mock.calls[0] as unknown as [string, { body: string }])[1].body);
  expect(sent.uuid).toBe(uuid);
});

test("a search that another one replaces hangs up, so the server can stop reading", async () => {
  const fetch = vi.fn((_: string, { signal }: RequestInit) => new Promise<Response>((_, no) => signal?.addEventListener("abort", no)));
  vi.stubGlobal("fetch", fetch);
  const replaced = new AbortController();
  const said = styr.search("knapp", replaced.signal);
  replaced.abort();
  expect(await said).toEqual({});
});

test("the next waiting thread is every one of them in turn", () => {
  const t = (id: string, over: object) => ({ id, title: id, state: "idle", archived: false, unread: false, updated: 1, ...over }) as any;
  styr.threads = { q: t("q", { state: "needs_you" }), f: t("f", { state: "failed" }), u: t("u", { unread: true }), r: t("r", {}) };
  styr.talks = { q: { rev: 0, items: [] }, f: { rev: 0, items: [] }, u: { rev: 0, items: [] }, r: { rev: 0, items: [] } };
  vi.stubGlobal("fetch", answer(true));
  vi.stubGlobal("document", { hasFocus: () => true });
  const seen = [1, 2, 3, 4].map(() => (styr.nextWaiting(), styr.current));
  expect(seen).toEqual(["q", "f", "u", "q"]);
});

test("an answer that ends under the list is read once the chat is back, and only in the same thread", () => {
  const t = (id: string) => ({ id, title: id, state: "idle", archived: false, unread: true, updated: 1 }) as any;
  const fetch = answer(true);
  vi.stubGlobal("fetch", fetch);
  styr.threads = { a: t("a"), b: t("b") };
  styr.current = "a";
  styr.show(true);
  styr.seen();
  expect(styr.threads.a.unread).toBe(true);
  expect(fetch).not.toHaveBeenCalled();
  styr.current = "b";
  styr.show(false);
  expect([styr.threads.a.unread, styr.threads.b.unread]).toEqual([true, true]);
  styr.show(true);
  styr.seen();
  styr.show(false);
  expect([styr.threads.a.unread, styr.threads.b.unread]).toEqual([true, false]);
  expect(fetch).toHaveBeenCalledOnce();
});

test("opening the search in the list does not forget the answer that ended under it", () => {
  const fetch = answer(true);
  vi.stubGlobal("fetch", fetch);
  styr.threads = { a: { id: "a", title: "a", state: "idle", archived: false, unread: true, updated: 1 } as any };
  styr.current = "a";
  styr.show(true);
  styr.seen();
  // Ctrl+K asks for the list again.
  styr.show(true);
  styr.show(false);
  expect(styr.threads.a.unread).toBe(false);
  expect(fetch).toHaveBeenCalledOnce();
});

test("every kind of news about a thread is taken in", async () => {
  const text = (id: number) => ({ id, ts: 0, kind: "note", text: "x" }) as const;
  vi.stubGlobal("fetch", answer(true, { threads: [], folders: [], limit: null, claude: true, rev: 0, items: [] }));
  await styr.load();
  styr.talks.c = { rev: 1, items: [text(1), text(2)] };
  styr.hear({ t: "drop", thread: "c", rev: 2, id: 1 });
  expect(styr.talks.c).toEqual({ rev: 2, items: [text(2)] });
});

test("an unacknowledged text survives window reload with its original id and is never resent automatically", async () => {
  vi.stubGlobal("localStorage", {
    getItem(key: string) { return Reflect.get(this, key) ?? null; },
    setItem(key: string, value: string) { Object.assign(this, { [key]: value }); },
    removeItem(key: string) { Reflect.deleteProperty(this, key); },
  });
  restore("fixture");
  const fetch = answer(false, { error: "offline" });
  vi.stubGlobal("fetch", fetch);
  styr.send("reload", "behåll mig", []);
  const uuid = styr.outbox.reload[0].uuid;
  await vi.waitFor(() => expect(styr.outbox.reload[0].error).toBe("offline"));
  vi.resetModules();
  const next = (await duringTest(import("./styr.svelte"))).styr;
  expect(next.outbox).toEqual({});
  next.outbox = (await duringTest(import("./outbox"))).restore("fixture");
  expect(next.outbox.reload?.[0]).toMatchObject({ uuid, text: "behåll mig" });
  expect(fetch).toHaveBeenCalledOnce();
  next.forget("reload", uuid);
  vi.resetModules();
  expect((await duringTest(import("./outbox"))).restore("fixture").reload).toBeUndefined();
});

test("the first text remains recoverable until thread creation is confirmed", async () => {
  const values = new Map<string,string>();
  vi.stubGlobal("localStorage", {
    setItem(key: string, value: string) { values.set(key, value); },
    removeItem(key: string) { values.delete(key); },
    getItem(key: string) { return values.get(key) ?? null; },
  });
  vi.stubGlobal("navigator", { locks: { request: (_: string, commit: () => boolean) => commit() } });
  await openDrafts("fixture");
  let resolve!: (response: Response) => void;
  const reply = new Promise<Response>((done) => { resolve = done; });
  vi.stubGlobal("fetch", async (_url: string, init: RequestInit) => {
    if (init.method === "POST") return reply;
    const { attempt } = JSON.parse(record()!);
    return Response.json({ rev: 1, items: [{ kind: "user", uuid: attempt.uuid, text: "första", images: [] }] });
  });
  const started = styr.create("/tmp/example", "första", [], null, null);
  const record = () => [...values.entries()].find(([key]) => key.endsWith(":new"))?.[1];
  await vi.waitFor(() => expect(record()).toBeDefined());
  const pending = JSON.parse(record()!).creating.text;
  resolve(new Response(JSON.stringify({ id: "created", items: [] })));
  await started;
  expect(pending).toBe("första");
  expect(record()).toBeUndefined();
});

test("a window never sends decisions to a server without decision IDs", async () => {
  const state = { threads: [], folders: [], limit: null, claude: true, items: [], rev: 0 };
  const fetch = answer(true, state);
  vi.stubGlobal("fetch", fetch);
  await styr.load();
  const ask = { id: 1, ts: 0, kind: "ask", request: "old", tool_id: null, what: "permission", tool: "Bash", input: {}, rules: [], reason: null, status: "open", answer: null } as const;
  styr.talks.a = { rev: 1, items: [{ ...ask, rules: [] }] };
  // Nothing but the missing decision IDs may hold the answer back.
  expect(styr.historyReady("a")).toBe(true);
  fetch.mockClear();
  expect(await styr.answer("a", { request: "old", choice: "allow" })).toBe(false);
  expect(fetch).not.toHaveBeenCalled();
  styr.decisionIds = true;
  expect(await styr.answer("a", { request: "old", choice: "allow" })).toBe(true);
  expect(fetch.mock.calls.map((call) => (call as unknown as [string])[0]).join()).toContain("/api/threads/a/v1/answer");
});

test("the user is told when the limit opens and the thread goes on, and not when it was sent by hand before that", async () => {
  vi.stubGlobal("fetch", answer(true, { threads: [], folders: [], limit: null, claude: true, rev: 0, items: [] }));
  await styr.load();
  const limit = (at: number, wait: boolean) => ({ at, which: "five_hour", paid: false, wait, rounds: 0, held: [] });
  const heard = (over: object) => {
    vi.mocked(native.notify).mockClear();
    styr.hear({ t: "thread", thread: "l", rev: 1, data: { id: "l", title: "l", state: "working", archived: false, unread: false, updated: 1, ...over } as any });
    return vi.mocked(native.notify).mock.calls.map((c) => c[1]);
  };
  const [past, ahead] = [Date.now() - 1000, Date.now() + 60_000];
  heard({});
  expect(heard({ state: "failed", error: "x", limit: limit(ahead, false) })).toEqual([expect.stringMatching(/^Limit opens /)]);
  expect(heard({ state: "failed", error: "x", limit: limit(ahead, true) })).toEqual([]);
  expect(heard({})).toEqual([]);
  heard({ state: "failed", error: "x", limit: limit(past, true) });
  expect(heard({})).toEqual(["The usage limit opened. Styr continued this thread."]);
  expect(heard({})).toEqual([]);
  // The limit stopped it again, and Styr waits for the new time as before.
  expect(heard({ state: "failed", error: "x", limit: limit(ahead, true) })).toEqual([]);
});
