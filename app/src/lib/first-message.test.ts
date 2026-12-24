import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import type { Picture } from "./styr.svelte";

const gif = { media: "image/gif", data: "Yw==" };
const png = { media: "image/png", data: "Yg==" };
const request = { cwd: "/tmp/example", text: "first", images: [gif] as Picture[], model: "opus" as string | null, mode: "plan" as string | null, copy: false };
type Request = typeof request;

/** Like the real one: a known UUID gives back its thread, whatever else the request says. */
let threads: Map<string, Request & { uuid: string }>;
let posts: (Request & { uuid: string })[];
let answer: "ok" | "lost" | "refused" | "never";
let withdrawn: boolean;
/** What the first thread holds once its first message is withdrawn. Another window can have sent it again. */
let left: unknown[] | null;

function memoryStore() {
  const values: Record<string, string> = {};
  return Object.assign(values, {
    setItem(key: string, value: string) { values[key] = value; },
    removeItem(key: string) { delete values[key]; },
    getItem(key: string) { return values[key] ?? null; },
  });
}

let serverToken: string;
function resetWindow() {
  // A digest already in progress can finish after Vitest moves on. Only reloads within this test share drafts.
  serverToken = crypto.randomUUID();
  threads = new Map();
  posts = [];
  answer = "ok";
  withdrawn = false;
  left = [];
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => boolean) => commit() } });
  vi.stubGlobal("localStorage", memoryStore());
  vi.stubGlobal("sessionStorage", memoryStore());
  vi.stubGlobal("window", { setTimeout: () => 0 });
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit) => {
    if (url.includes("/withdraw?")) return Response.json({ withdrawn });
    if (withdrawn && init.method !== "POST" && url.endsWith("/thread-0")) return Response.json({ rev: 1, items: left });
    if (init.method !== "POST") {
      const first = [...threads.values()].find((_, i) => url.endsWith("/thread-" + i));
      return Response.json({ rev: 1, items: first ? [{ ...first, images: first.images.map((_, i) => i + 1), kind: "user", id: 1, status: "read" }] : [] });
    }
    const post = JSON.parse(String(init.body));
    posts.push(post);
    if (answer === "refused") return Response.json({ error: "refused" }, { status: 400 });
    if (!threads.has(post.uuid)) threads.set(post.uuid, post);
    if (answer === "never") return new Promise<Response>(() => {});
    if (answer === "lost") throw new TypeError("connection reset");
    return Response.json({ id: "thread-" + [...threads.keys()].indexOf(post.uuid) });
  }));
}
beforeEach(resetWindow);
afterEach(() => vi.unstubAllGlobals());

/** A window opened anew: only what was stored is left. */
async function boot() {
  vi.resetModules();
  const drafts = await duringTest(import("./drafts.svelte"));
  await duringTest(drafts.openDrafts(serverToken));
  const { styr } = await duringTest(import("./styr.svelte"));
  vi.spyOn(styr, "pictureData").mockImplementation(async id => threads.get(posts.at(-1)!.uuid)!.images[id - 1]);
  const send = ({ cwd, text, images, model, mode, copy }: Request) => styr.create(cwd, text, images, model, mode, copy);
  /** As the composer does it: what was not taken comes back. */
  async function submit(change: Partial<Request> = {}) {
    const all = { ...request, ...change };
    const ok = await send(all);
    if (!ok) await drafts.returnDraft("new", all.text, all.images);
    return ok;
  }
  return { ...drafts, styr, send, submit };
}
const record = () => Object.entries(localStorage).find(([key]) => key.startsWith("thread-draft:") && key.endsWith(":new"))?.[1] as string | undefined;
const ids = () => posts.map((p) => p.uuid);

test("a first message still in flight survives replacement in a second tab", async () => {
  const a = await boot();
  answer = "never";
  void a.send(request);
  await vi.waitFor(() => expect(posts).toHaveLength(1));
  const other = await boot();
  await other.keep("new", "replacement", [png]);
  a.checkpointDrafts();
  const next = await boot();
  expect(next.drafts.new).toBe("replacement");
  expect(next.pictures.new).toEqual([png]);
  expect(next.localCopies.new).toEqual({ text: request.text, images: request.images });
  expect(posts).toHaveLength(1);
});

test("two windows reading the same saved creation use one ID even if the clear is late", async () => {
  const a = await boot();
  await a.keep("new", request.text, request.images);
  const original = record()!;
  const key = Object.keys(localStorage).find(k => k.endsWith(":new"))!;
  const other = await boot();
  expect(await a.submit()).toBe(true);
  localStorage.setItem(key, original);
  expect(await other.submit()).toBe(true);
  expect(ids()[0]).toBe(ids()[1]);
  expect(threads.size).toBe(1);
});

test("a reused ID with different text cannot confirm the first message", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  threads.get(posts[0].uuid)!.text = "another message";
  answer = "ok";
  expect(await w.submit()).toBe(false);
  expect(w.drafts.new).toBe(request.text);
  expect(w.pictures.new).toEqual(request.images);
});

test("sending the same first message again after a lost answer opens the thread it made", async () => {
  const w = await boot();
  answer = "lost";
  expect(await w.submit()).toBe(false);
  expect(w.drafts.new).toBe("first");
  expect(posts).toHaveLength(1);
  answer = "ok";
  expect(await w.submit()).toBe(true);
  expect(ids()[1]).toBe(ids()[0]);
  expect(threads.size).toBe(1);
  expect(w.styr.current).toBe("thread-0");
  expect(record()).toBeUndefined();
});

test.each(["lost", "never"] as const)("a draft restored after a restart keeps its message ID when the answer was %s", async (how) => {
  const before = await boot();
  answer = how;
  if (how === "lost") await before.submit();
  else {
    void before.send(request);
    await vi.waitFor(() => expect(posts).toHaveLength(1));
  }
  // Twice, since a restored draft is saved again when the composer opens.
  for (let i = 0; i < 2; i++) {
    const w = await boot();
    expect(w.drafts.new).toBe("first");
    expect(w.pictures.new).toEqual([gif]);
    await w.keep("new", w.drafts.new, w.pictures.new);
  }
  const w = await boot();
  expect(posts).toHaveLength(1);
  answer = "ok";
  expect(await w.submit({ text: w.drafts.new, images: w.pictures.new })).toBe(true);
  expect(posts).toHaveLength(2);
  expect(ids()[1]).toBe(ids()[0]);
  expect(threads.size).toBe(1);
});

test.each<[string, Partial<Request>]>([
  ["text", { text: "first, but shorter" }],
  ["another picture", { images: [png] }],
  ["one more picture", { images: [gif, png] }],
  ["no picture", { images: [] }],
  ["picture type", { images: [{ ...gif, media: "image/png" }] }],
  ["folder", { cwd: "/tmp/other" }],
  ["model", { model: null }],
  ["mode", { mode: null }],
  ["working copy", { copy: true }],
])("a first message with a changed %s is a new one, also after a restart", async (_, change) => {
  answer = "lost";
  await (await boot()).submit();
  const w = await boot();
  answer = "ok";
  expect(await w.submit(change)).toBe(true);
  expect(ids()[1]).not.toBe(ids()[0]);
  expect(threads.size).toBe(2);
  expect(posts[1]).toMatchObject({ ...request, ...change });
});

test("a draft edited before a restart is a new message, and an edit that was undone is not", async () => {
  answer = "lost";
  const before = await boot();
  await before.submit();
  await before.keep("new", "first and more", [gif]);
  let w = await boot();
  expect(w.drafts.new).toBe("first and more");
  await w.keep("new", "first", [gif]);
  w = await boot();
  await w.submit({ text: w.drafts.new, images: w.pictures.new });
  expect(ids()[1]).toBe(ids()[0]);
  await w.keep("new", "first and more", [gif]);
  w = await boot();
  answer = "ok";
  await w.submit({ text: w.drafts.new, images: w.pictures.new });
  expect(ids()[2]).not.toBe(ids()[0]);
  expect(threads.size).toBe(2);
});

test("words written while the first message was on its way make it a new one", async () => {
  const before = await boot();
  answer = "never";
  void before.send(request);
  await vi.waitFor(() => expect(posts).toHaveLength(1));
  await before.keep("new", "and this");
  const w = await boot();
  expect(w.drafts.new).toBe("first\nand this");
  answer = "ok";
  await w.submit({ text: w.drafts.new, images: w.pictures.new });
  expect(ids()[1]).not.toBe(ids()[0]);
});

test.each([false, true])("the same words written again after the draft was cleared are a new message (restart: %s)", async (restart) => {
  let w = await boot();
  answer = "lost";
  await w.submit();
  await w.keep("new", "");
  expect(record()).toBeUndefined();
  if (restart) w = await boot();
  answer = "ok";
  await w.submit();
  expect(ids()[1]).not.toBe(ids()[0]);
  expect(threads.size).toBe(2);
});

test("the same words after a confirmed first message start another thread", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  answer = "ok";
  await w.submit();
  await w.submit();
  expect(ids()[1]).toBe(ids()[0]);
  expect(ids()[2]).not.toBe(ids()[0]);
  expect(threads.size).toBe(2);
});

test("a refused first message can be sent again unchanged", async () => {
  const w = await boot();
  answer = "refused";
  await w.submit();
  expect(threads.size).toBe(0);
  answer = "ok";
  expect(await w.submit()).toBe(true);
  expect(threads.size).toBe(1);
});

test("a changed message that could not be saved is not sent, and leaves the ID of the one before it", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  const { setItem } = localStorage;
  localStorage.setItem = () => { throw Error("full"); };
  expect(await w.submit({ text: "changed" })).toBe(false);
  expect(posts).toHaveLength(1);
  localStorage.setItem = setItem;
  answer = "ok";
  await w.submit();
  expect(ids()[1]).toBe(ids()[0]);
});

test("words written before the first message is saved stay in the draft once", async () => {
  const before = await boot();
  answer = "never";
  void before.send(request);
  void before.keep("new", "next");
  await vi.waitFor(() => expect(posts).toHaveLength(1));
  const w = await boot();
  expect(w.drafts.new).toBe("first\nnext");
  expect(w.pictures.new).toEqual([gif]);
});

test("a first message that was taken back is not mistaken for sent", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  answer = "ok";
  withdrawn = true;
  expect(await w.submit()).toBe(false);
  expect(w.styr.current).toBeNull();
  expect(w.drafts.new).toBe("first");
  expect(w.pictures.new).toEqual([gif]);
  expect(posts).toHaveLength(2);
  // The next try is the user's own, and starts over.
  const after = await boot();
  expect(await after.submit()).toBe(true);
  expect(ids()[2]).not.toBe(ids()[0]);
});

test("a first message that was sent again and then taken back is not left unconfirmed for good", async () => {
  answer = "lost";
  await (await boot()).submit();
  answer = "ok";
  const again = crypto.randomUUID();
  const receipts: Record<string, object> = { [ids()[0]]: { withdrawn: false, replacement: again }, [again]: { withdrawn: true } };
  const server = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (url, init) => {
    const asked = new URL(String(url), "http://localhost").searchParams.get("uuid");
    if (asked) return Response.json(receipts[asked]);
    if (init?.method !== "POST" && String(url).endsWith("/thread-0")) return Response.json({ rev: 1, items: [] });
    return server(url, init);
  });
  const w = await boot();
  expect(await w.submit()).toBe(false);
  expect(w.styr.toast?.text).toContain("already took this message back");
  expect(w.styr.toast?.text).toContain("may have read it");
  expect(w.styr.current).toBeNull();
  expect(w.drafts.new).toBe("first");
  expect(w.pictures.new).toEqual([gif]);
  expect(threads.size).toBe(1);
  // The next try is the user's own, and starts over.
  expect(await w.submit()).toBe(true);
  expect(ids()[2]).not.toBe(ids()[0]);
});

test.each([false, true])("a first message sent again opens its thread, unless that one was taken back and others are left (%s)", async (back) => {
  answer = "lost";
  await (await boot()).submit();
  answer = "ok";
  const again = crypto.randomUUID();
  const row = { kind: "user", id: 9, status: "read", ...(back ? { uuid: "other", text: "other", images: [] } : { uuid: again, text: "first", images: [1] }) };
  const server = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (url, init) => {
    const asked = new URL(String(url), "http://localhost").searchParams.get("uuid");
    if (asked) return Response.json(asked === again ? { withdrawn: back } : { withdrawn: false, replacement: again });
    if (init?.method !== "POST" && String(url).endsWith("/thread-0")) return Response.json({ rev: 1, items: [row] });
    return server(url, init);
  });
  const w = await boot();
  expect(await w.submit()).toBe(!back);
  expect(w.styr.current).toBe(back ? null : "thread-0");
  if (back) {
    expect(w.styr.toast?.text).toContain("may include it");
    expect(w.drafts.new).toBe("first");
  }
  expect(new Set(ids()).size).toBe(1);
  expect(threads.size).toBe(1);
});

test("a receipt that cannot be read for the message sent again settles nothing", async () => {
  answer = "lost";
  await (await boot()).submit();
  answer = "ok";
  const again = crypto.randomUUID();
  const server = vi.mocked(fetch).getMockImplementation()!;
  vi.mocked(fetch).mockImplementation(async (url, init) => {
    const asked = new URL(String(url), "http://localhost").searchParams.get("uuid");
    if (asked) return Response.json(asked === again ? {} : { withdrawn: false, replacement: again });
    if (init?.method !== "POST" && String(url).endsWith("/thread-0")) return Response.json({ rev: 1, items: [] });
    return server(url, init);
  });
  const w = await boot();
  for (let i = 0; i < 2; i++) {
    expect(await w.submit()).toBe(false);
    expect(w.styr.toast?.text).not.toContain("already took");
    expect(w.drafts.new).toBe("first");
    expect(w.pictures.new).toEqual([gif]);
  }
  expect(new Set(ids()).size).toBe(1);
});

test.each(["first", "edited in the other window"])("a first message taken back and perhaps sent again is never called unsent: %s", async text => {
  answer = "lost";
  await (await boot()).submit();
  answer = "ok";
  withdrawn = true;
  left = [{ kind: "user", id: 9, uuid: "from-another-window", status: "queued", text, images: [] }];
  // The warning comes back after a reload, since the first one may never have been read.
  let w = await boot();
  for (let i = 0; i < 2; i++) {
    w = await boot();
    expect(await w.submit()).toBe(false);
    expect(w.styr.toast?.text).toContain("may include it");
    expect(w.styr.toast?.text).toContain("Nothing was sent now");
    expect(w.styr.current).toBeNull();
    expect(w.drafts.new).toBe("first");
    expect(w.pictures.new).toEqual([gif]);
  }
  expect(new Set(ids()).size).toBe(1);
  // Told in this window, the user's next try is a new message.
  expect(await w.submit()).toBe(true);
  expect(ids()[3]).not.toBe(ids()[0]);
  expect(threads.size).toBe(2);
});

test("a warning about one first message does not cover the next", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  answer = "ok";
  withdrawn = true;
  left = [{ kind: "user", id: 9, uuid: "from-another-window", status: "queued", text: "first", images: [] }];
  expect(await w.submit()).toBe(false);
  answer = "lost";
  expect(await w.submit({ text: "second" })).toBe(false);
  expect(await w.submit({ text: "second" })).toBe(false);
  expect(ids()[2]).not.toBe(ids()[0]);
  expect(ids()[3]).toBe(ids()[2]);
});

test("a withdrawn first message whose thread cannot be read stays unconfirmed", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  answer = "ok";
  withdrawn = true;
  left = null;
  for (let i = 0; i < 2; i++) {
    expect(await w.submit()).toBe(false);
    expect(w.styr.toast?.text).not.toContain("already took");
    expect(w.drafts.new).toBe("first");
    expect(w.pictures.new).toEqual([gif]);
  }
  expect(new Set(ids()).size).toBe(1);
});

test("an empty success response keeps the original text, picture and retry ID", async () => {
  const w = await boot();
  vi.mocked(fetch).mockResolvedValueOnce(new Response(""));
  expect(await w.submit()).toBe(false);
  expect(w.styr.toast?.text).toContain("could not confirm");
  expect(w.styr.current).toBeNull();
  const next = await boot();
  expect(next.drafts.new).toBe(request.text);
  expect(next.pictures.new).toEqual([gif]);
  expect(JSON.parse(record()!).attempt.uuid).toBeTruthy();
});

test("an older server returning an empty thread on retry cannot confirm delivery", async () => {
  const w = await boot();
  answer = "lost";
  await w.submit();
  answer = "ok";
  vi.mocked(fetch).mockResolvedValueOnce(Response.json({ id: "empty" }));
  expect(await w.submit()).toBe(false);
  expect(w.styr.toast?.text).toContain("could not confirm");
  expect(w.styr.current).toBeNull();
  expect(w.drafts.new).toBe(request.text);
  expect(w.pictures.new).toEqual([gif]);
  expect(JSON.parse(record()!).attempt.uuid).toBe(posts[0].uuid);
});

test.each([false, true])("a retry preserves another window's draft after restart (new edits: %s)", async edits => {
  answer = "lost";
  await (await boot()).submit();
  const other = await boot();
  await other.keep("thread-0", "existing", [png]);
  const w = await boot();
  answer = "ok";
  const sent = w.submit();
  if (edits) await w.keep("new", "next", [gif]);
  expect(await sent).toBe(true);
  const reopened = await boot();
  expect(reopened.drafts["thread-0"]).toBe("existing");
  expect(reopened.pictures["thread-0"]).toEqual([png]);
  expect(reopened.drafts.new).toBe(edits ? "next" : undefined);
  if (edits) expect(reopened.pictures.new).toEqual([gif]);
  expect(posts).toHaveLength(2);
  expect(threads.size).toBe(1);
});

test("a full destination leaves the next draft separate from the confirmed message", async () => {
  const w = await boot();
  const set = localStorage.setItem;
  localStorage.setItem = (key, value) => {
    if (key.endsWith(":thread-0")) throw new Error("full");
    set(key, value);
  };
  const sent = w.submit();
  await w.keep("new", "next", [png]);
  expect(await sent).toBe(true);
  const reopened = await boot();
  expect(reopened.drafts.new).toBe("next");
  expect(reopened.pictures.new).toEqual([png]);
  expect(JSON.parse(record()!).attempt).toBeUndefined();
  expect(posts).toHaveLength(1);
});

test("a pending withdrawal is preserved when a draft moves into its thread", async () => {
  const w = await boot();
  await w.prepareWithdrawal("thread-0", { text: "pending", images: [gif], uuid: "pending" });
  await w.transferNewDraft("thread-0");
  await w.keep("new", "next", [png]);
  await w.transferNewDraft("thread-0");
  const next = await boot();
  expect(next.hasWithdrawals("thread-0", "pending")).toBe(true);
  await next.settleWithdrawal("thread-0", "pending", true);
  expect(next.drafts["thread-0"]).toBe("pending\nnext");
  expect(next.pictures["thread-0"]).toEqual([gif, png]);
});

test("the message is stored once, and what was edited away is not kept", async () => {
  const secret = { cwd: "/tmp/private-folder", text: "private words", images: [{ media: "image/gif", data: "cHJpdmF0ZQ==" }] };
  const w = await boot();
  const count = (what: string) => JSON.stringify([{ ...localStorage }, { ...sessionStorage }]).split(what).length - 1;
  answer = "never";
  void w.send({ ...request, ...secret });
  await vi.waitFor(() => expect(posts).toHaveLength(1));
  expect([count(secret.text), count(secret.images[0].data), count(secret.cwd)]).toEqual([1, 1, 0]);
  expect(count(ids()[0])).toBe(1);
  const next = await boot();
  answer = "lost";
  await next.submit(secret);
  expect([count(secret.text), count(secret.images[0].data), count(secret.cwd)]).toEqual([1, 1, 0]);
  await next.keep("new", "something else");
  expect([count(secret.text), count(secret.images[0].data), count(secret.cwd)]).toEqual([0, 0, 0]);
});

test.each([{}, null, "x", { uuid: 1, digest: 2 }, { uuid: "not-an-id", digest: "x" }])("a damaged message ID (%j) never costs the draft", async (attempt) => {
  const before = await boot();
  answer = "lost";
  await before.submit();
  const key = Object.keys(localStorage).find((k) => k.endsWith(":new"))!;
  localStorage.setItem(key, JSON.stringify({ ...JSON.parse(record()!), attempt }));
  const w = await boot();
  expect(w.drafts.new).toBe("first");
  answer = "ok";
  expect(await w.submit()).toBe(true);
  expect(ids()[1]).toMatch(/^[0-9a-f-]{36}$/);
  expect(ids()[1]).not.toBe(ids()[0]);
});

test("opening drafts late cannot take the next test's checkpoint", async () => {
  const previous = await boot();
  const previousToken = serverToken;
  resetWindow();
  const first = await boot();
  await first.keep("new", "saved");
  const next = await boot();
  expect(next.drafts.new).toBe("saved");

  const key = Object.keys(localStorage).find(k => k.endsWith(":new"))!;
  vi.spyOn(navigator.locks, "request").mockResolvedValueOnce(false);
  await next.keep("new", "pending");
  next.checkpointDrafts();
  const checkpoint = sessionStorage.getItem(key);
  expect(checkpoint).toBeTruthy();

  await previous.openDrafts(previousToken);
  expect(sessionStorage.getItem(key)).toBe(checkpoint);
  expect(record()).toContain("saved");
});
