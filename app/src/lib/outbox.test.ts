import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import { forgetSaved, remember, restart, restore } from "./outbox";
import type { Outgoing } from "./styr.svelte";

const CHECK_FIRST = "Check the thread before trying again";
const said = (uuid: string, text = uuid): Outgoing => ({ uuid, text, images: [], error: null });

/** Like a browser's: entries are own keys, and do not come back in the order they were written. */
function storage() {
  const kept = new Map<string, string>();
  const methods: Record<string, unknown> = {
    getItem: (k: string) => kept.get(k) ?? null,
    setItem: (k: string, v: string) => void kept.set(k, String(v)),
    removeItem: (k: string) => void kept.delete(k),
  };
  return new Proxy({} as Record<string, string>, {
    get: (_, k) => methods[k as string] ?? kept.get(k as string),
    set: (_, k, v) => (kept.set(k as string, String(v)), true),
    ownKeys: () => [...kept.keys()].sort(),
    getOwnPropertyDescriptor: (_, k) => (kept.has(k as string) ? { value: kept.get(k as string), enumerable: true, configurable: true } : undefined),
  });
}

/** The window as it is after a reload: new modules, the same storage. */
async function reload() {
  vi.resetModules();
  const { styr } = await duringTest(import("./styr.svelte"));
  expect(styr.outbox).toEqual({});
  const { restore } = await duringTest(import("./outbox"));
  styr.outbox = restore(scope);
  return { styr };
}

/** Runs `look` again whenever the window would draw again. Tests get the server's `svelte`, where nothing is followed, so
 * this takes the same runtime as `$state` in the compiled `styr`. The name is a variable because it has no types. */
async function watch(look: () => void): Promise<() => void> {
  const runtime = "svelte/internal/client";
  const { effect_root, render_effect } = await duringTest(import(/* @vite-ignore */ runtime));
  return effect_root(() => render_effect(look));
}

/** A server that takes in a message once per id, as the real one does. The first `lost` answers never arrive. */
function server(lost: number) {
  const items: Record<string, { uuid: string; text: string }[]> = {};
  const posts: { thread: string; uuid: string }[] = [];
  const fetch = vi.fn(async (url: string, init: { method: string; body?: string }) => {
    const thread = url.split("/api/threads/")[1].split("/")[0];
    const has = (items[thread] ??= []);
    if (init.method === "POST") {
      const { uuid, text } = JSON.parse(init.body!);
      posts.push({ thread, uuid });
      if (!has.some((i) => i.uuid === uuid)) has.push({ uuid, text });
      if (lost-- > 0) throw new TypeError("connection lost");
      return { ok: true, status: 200, json: async () => ({}) };
    }
    return { ok: true, status: 200, json: async () => ({ rev: 1, items: has.map((i, id) => ({ id, ts: 0, kind: "user", images: [], status: "read", ...i })) }) };
  });
  vi.stubGlobal("fetch", fetch);
  return { items, posts };
}

const scope = "fixture";
beforeEach(() => {
  vi.stubGlobal("localStorage", storage());
  restore(scope);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

test("the window is told when a message is sent, fails and is gone", async () => {
  server(1);
  const { styr } = await reload();
  const seen: string[] = [];
  const stop = await watch(() => void seen.push((styr.outbox.a ?? []).map((o) => `${o.text}:${o.error ? "failed" : "sending"}`).join()));
  styr.send("a", "hej", []);
  await vi.waitFor(() => expect(seen.at(-1)).toBe("hej:failed"));
  await styr.deliver("a", styr.outbox.a[0].uuid);
  await vi.waitFor(() => expect(seen.at(-1)).toBe(""));
  expect(seen.slice(0, 3)).toEqual(["", "hej:sending", "hej:failed"]);
  stop();
});

test("unconfirmed messages come back in the order they were written", () => {
  vi.spyOn(Date, "now").mockReturnValue(1000);
  for (const uuid of ["c", "a", "b"]) remember("t", said(uuid));
  expect(restore(scope).t.map((o) => o.uuid)).toEqual(["c", "a", "b"]);
});

test("what is written after a reload comes last, also when the clock has gone back", async () => {
  const now = vi.spyOn(Date, "now").mockReturnValue(2000);
  remember("t", said("b"));
  vi.resetModules();
  const next = await duringTest(import("./outbox"));
  next.restore(scope);
  now.mockReturnValue(1000);
  next.remember("t", said("a"));
  expect(next.restore(scope).t.map((o) => o.uuid)).toEqual(["b", "a"]);
});

test("an unscoped record stays intact and hidden even when its UUID matches", () => {
  remember("t", said("a"));
  const legacy = JSON.stringify({ thread: "t", message: said("a", "unknown") });
  localStorage.setItem("outgoing:a", legacy);
  expect(restore(scope).t.map((o) => o.text)).toEqual(["a"]);
  forgetSaved("a");
  expect(localStorage.getItem("outgoing:a")).toBe(legacy);
});

test("scoped records without a timestamp precede newer ones", () => {
  remember("t", said("a"));
  localStorage.setItem("server-outgoing:fixture:z", JSON.stringify({ thread: "t", message: said("z") }));
  expect(restore(scope).t.map(o => o.uuid)).toEqual(["z", "a"]);
});

test.each(["text", "picture", "other thread"])("a successful POST does not confirm a different %s", async mismatch => {
  const { styr } = await reload();
  const images = [{ media: "image/png", data: "QQ==" }];
  vi.spyOn(styr, "pictureData").mockResolvedValue(mismatch === "picture" ? { media: "image/png", data: "Qg==" } : images[0]);
  const out = { ...said("same", "local"), images };
  remember("a", out);
  styr.outbox.a = [out];
  styr.talks.a = { rev: 0, items: [] };
  const row = { kind: "user", uuid: out.uuid, id: 1, status: "read", text: mismatch === "text" ? "other" : "local", images: [1] };
  vi.stubGlobal("fetch", vi.fn(async (_url, init) => Response.json(init.method === "POST" ? {} :
    { rev: 1, items: mismatch === "other thread" ? [] : [row] })));
  await styr.deliver("a", out.uuid);
  expect(styr.outbox.a[0].error).toBeTruthy();
  expect((await reload()).styr.outbox.a[0]).toMatchObject({ uuid: out.uuid, text: out.text, images });
});

test("a lost confirmation, a reload and a retry give one message with the same id", async () => {
  const { items, posts } = server(1);
  const before = (await reload()).styr;
  before.send("a", "en gång", []);
  await vi.waitFor(() => expect(before.outbox.a[0].error).toBeTruthy());
  const { uuid } = before.outbox.a[0];

  const { styr } = await reload();
  expect(styr.outbox.a).toEqual([{ ...said(uuid, "en gång"), error: CHECK_FIRST }]);
  expect(posts).toHaveLength(1);
  styr.talks.a = { rev: 0, items: [] };
  await styr.deliver("a", uuid);
  expect(posts).toEqual([{ thread: "a", uuid }, { thread: "a", uuid }]);
  expect(items.a).toEqual([{ uuid, text: "en gång" }]);
  expect(styr.outbox.a).toEqual([]);
  expect((await reload()).styr.outbox).toEqual({});
});

test("opening the thread after a reload clears what the server already has, without sending", async () => {
  const { posts } = server(1);
  const before = (await reload()).styr;
  before.send("a", "framme", []);
  await vi.waitFor(() => expect(before.outbox.a[0].error).toBeTruthy());

  const { styr } = await reload();
  styr.threads = { a: { id: "a", title: "a", state: "idle", archived: false, unread: false, updated: 1 } as any };
  styr.open("a");
  await vi.waitFor(() => expect(styr.outbox.a).toEqual([]));
  expect(posts).toHaveLength(1);
  expect(restore(scope)).toEqual({});
});

test("a retry that fails again is still there after the next reload", async () => {
  server(2);
  remember("a", said("1"));
  const { styr } = await reload();
  await styr.deliver("a", "1");
  expect(styr.outbox.a[0].error).toBeTruthy();
  expect((await reload()).styr.outbox.a.map((o) => o.uuid)).toEqual(["1"]);
});

test("the same words in two threads stay apart through reload and retry", async () => {
  const { posts } = server(0);
  remember("a", said("1", "lika"));
  remember("b", said("2", "lika"));
  const { styr } = await reload();
  await styr.deliver("b", "1");
  expect(posts).toEqual([]);
  await styr.deliver("a", "1");
  expect(posts).toEqual([{ thread: "a", uuid: "1" }]);
  expect(styr.outbox.b.map((o) => o.uuid)).toEqual(["2"]);
  expect(Object.keys(restore(scope))).toEqual(["b"]);
});

test("pictures come back whole, and forgetting takes only one message", () => {
  const images = [{ media: "image/png", data: "AAEC" }];
  remember("a", { ...said("1"), images });
  remember("a", said("2"));
  expect(restore(scope).a[0].images).toEqual(images);
  forgetSaved("1");
  expect(restore(scope).a.map((o) => o.uuid)).toEqual(["2"]);
});

test("a full storage says no, and keeps what was saved before", () => {
  remember("a", said("1"));
  const kept = localStorage;
  const setItem = () => {
    throw new DOMException("full", "QuotaExceededError");
  };
  vi.stubGlobal("localStorage", { setItem });
  expect(remember("a", said("2"))).toBe(false);
  vi.stubGlobal("localStorage", kept);
  expect(restore(scope).a.map((o) => o.uuid)).toEqual(["1"]);
});

test("damaged records and other keys are passed over", () => {
  remember("a", said("1"));
  localStorage.setItem("draft:a", "utkast");
  localStorage.setItem("server-outgoing:fixture:x", "{");
  localStorage.setItem("server-outgoing:fixture:y", "null");
  localStorage.setItem("server-outgoing:fixture:z", JSON.stringify({ thread: "b", message: said("another") }));
  expect(Object.keys(restore(scope))).toEqual(["a"]);
  expect(restore(scope).a.map((o) => o.uuid)).toEqual(["1"]);
});

test("a damaged thread key cannot stop recovery of other conversations", () => {
  for (const key of ["constructor", "__proto__", "toString"]) remember(key, said(key));
  remember("normal", said("keep"));
  expect(restore(scope).normal.map(m => m.uuid)).toEqual(["keep"]);
});

test("a missing revision during a pending snapshot triggers a fresh read without another event", async () => {
  const { styr } = await reload();
  const reply = (data: unknown) => ({ ok: true, json: async () => data });
  const fetch = vi.fn().mockResolvedValueOnce(reply({ threads: [{ id: "a", state: "idle" }], folders: [], limit: null, claude: true }))
    .mockResolvedValueOnce(reply({ rev: 2, items: [] }))
    .mockResolvedValueOnce(reply({ rev: 4, items: [] }));
  vi.stubGlobal("fetch", fetch);
  await styr.load();
  styr.open("a");
  styr.hear({ t: "drop", thread: "a", rev: 4, id: 1 });
  await vi.waitFor(() => expect(styr.talks.a?.rev).toBe(4));
  expect(fetch).toHaveBeenCalledTimes(3);
});

test.each(["exact", "text", "picture", "missing", "legacy", "withdrawn"])("Send now receipt: %s", async scenario => {
  const { styr } = await reload();
  const images = [{ media: "image/png", data: "QQ==" }];
  const out = { ...said("original", "local"), images };
  remember("a", out);
  styr.outbox.a = [out];
  styr.talks.a = { rev: 0, items: [] };
  vi.spyOn(styr, "pictureData").mockResolvedValue(scenario === "picture" ? { media: "image/png", data: "Qg==" } : images[0]);
  const row = { kind: "user", uuid: "latest", id: 1, status: "read", text: scenario === "text" ? "other" : "local", images: [1] };
  const receipt = { withdrawn: scenario === "withdrawn", replacement: scenario === "legacy" ? undefined : "latest" };
  vi.stubGlobal("fetch", vi.fn(async (url, init) => {
    if (init.method === "POST") return Response.json({});
    if (String(url).endsWith("/api/threads/a/withdraw?uuid=original")) return Response.json(receipt);
    return Response.json({ rev: 1, items: scenario === "missing" ? [] : [row] });
  }));
  await styr.deliver("a", out.uuid);
  if (scenario === "exact") {
    expect(styr.outbox.a).toEqual([]);
    expect(restore(scope)).toEqual({});
  } else {
    expect(styr.outbox.a[0].error).toBeTruthy();
    expect(restore(scope).a[0]).toMatchObject({ uuid: out.uuid, text: out.text, images });
  }
});

test("a withdrawn follow-up keeps one durable slot across retries and stale windows", async () => {
  vi.stubGlobal("navigator", { locks: { request: (_key: string, commit: () => void) => commit() } });
  const old = { ...said("original"), images: [{ media: "image/gif", data: "Yw==" }] };
  expect(remember("t", old)).toBe(true);
  expect(await restart("another", old)).toBeNull();
  expect(await restart("t", { ...old, images: [] })).toBeNull();
  const next = await restart("t", old);
  expect(next?.uuid).not.toBe(old.uuid);
  expect(await restart("t", old)).toBeNull();
  expect(remember("t", old)).toBe(false);
  forgetSaved(old.uuid);
  expect(restore(scope).t).toEqual([{ ...next, error: CHECK_FIRST }]);
  const last = await restart("t", next!);
  expect(last?.uuid).not.toBe(next?.uuid);
  forgetSaved(next!.uuid, next!.slot);
  expect(restore(scope).t).toEqual([{ ...last, error: CHECK_FIRST }]);
  forgetSaved(last!.uuid, last!.slot);
  expect(restore(scope)).toEqual({});
});
