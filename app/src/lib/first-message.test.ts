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
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => boolean) => commit() } });
  vi.stubGlobal("localStorage", memoryStore());
  vi.stubGlobal("sessionStorage", memoryStore());
  vi.stubGlobal("window", { setTimeout: () => 0 });
  vi.stubGlobal("fetch", vi.fn(async (url: string, init: RequestInit) => {
    if (url.includes("/withdraw?")) return Response.json({ withdrawn });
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
])("a first message with changed %s is new after restart", async (_, change) => {
  answer = "lost";
  await (await boot()).submit();
  const w = await boot();
  answer = "ok";
  expect(await w.submit(change)).toBe(true);
  expect(ids()[1]).not.toBe(ids()[0]);
  expect(threads.size).toBe(2);
  expect(posts[1]).toMatchObject({ ...request, ...change });
});

test.each<[string, Partial<Request>]>([
  ["folder", { cwd: "/tmp/other" }],
  ["model", { model: null }],
  ["mode", { mode: null }],
  ["working copy", { copy: true }],
])("an unchanged first message keeps its ID after a changed %s", async (_, change) => {
  answer = "lost";
  await (await boot()).submit();
  const w = await boot();
  answer = "ok";
  expect(await w.submit(change)).toBe(true);
  expect(ids()[1]).toBe(ids()[0]);
  expect(threads.size).toBe(1);
  expect(w.styr.toast?.text).toContain("settings");
});

test("a legacy attempt cannot silently start a second thread under new defaults", async () => {
  answer = "lost";
  await (await boot()).submit();
  const key = Object.keys(localStorage).find(k => k.endsWith(":new"))!;
  const saved = JSON.parse(record()!);
  delete saved.attempt.content;
  localStorage.setItem(key, JSON.stringify(saved));
  const w = await boot();
  answer = "ok";
  expect(await w.submit({ model: "sonnet" })).toBe(false);
  expect(posts).toHaveLength(1);
  expect(w.styr.toast?.text).toContain("older draft");
  expect(w.drafts.new).toBe(request.text);
  expect(w.pictures.new).toEqual([gif]);
  expect(await w.submit()).toBe(true);
  expect(ids()[1]).toBe(ids()[0]);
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

test("a confirmed take-back keeps the other window's edits and typing during the retry", async () => {
  answer = "lost";
  await (await boot()).submit();
  const a = await boot();
  const b = await boot();
  const uuid = ids()[0];
  await b.prepareWithdrawal("thread-0", { text: request.text, images: [gif], uuid });
  await b.settleWithdrawal("thread-0", uuid, true);
  await b.keep("thread-0", "edited in B", [png]);
  withdrawn = true;
  answer = "ok";
  const retry = a.submit();
  await a.keep("new", "next in A", [gif]);
  expect(await retry).toBe(true);
  const reopened = await boot();
  expect(reopened.drafts.new).toBe("next in A");
  expect(reopened.pictures.new).toEqual([gif]);
  expect(reopened.drafts["thread-0"]).toBe("edited in B");
  expect(reopened.pictures["thread-0"]).toEqual([png]);
  expect(JSON.parse(record()!).attempt).toBeUndefined();
  expect(ids()).toEqual([uuid, uuid]);
});

test("a returned message handed to the outbox needs its own row before New thread retires", async () => {
  answer = "lost";
  await (await boot()).submit();
  const uuid = ids()[0];
  const b = await boot();
  const thread = "thread-0";
  const draft = { text: "edited in B", images: [png] };
  await b.prepareWithdrawal(thread, { text: request.text, images: [gif], uuid });
  await b.settleWithdrawal(thread, uuid, true);
  await b.keep(thread, draft.text, draft.images);
  const links = () => Object.keys(localStorage).filter(key => key.includes(":first-sent:"));
  expect(await b.claimDraft(thread, draft, () => true, () => false)).toBe(false);
  expect(links()).toHaveLength(0);
  let outgoing = "";
  expect(await b.claimDraft(thread, draft, () => true, id => { outgoing = id; return true; })).toBe(true);
  expect(links()).toHaveLength(1);
  expect(localStorage.getItem(links()[0])).not.toContain(draft.text);
  withdrawn = true;
  answer = "ok";
  threads.clear();
  threads.set(uuid, { ...request, uuid: "another-message" });
  const a = await boot();
  expect(await a.submit()).toBe(false);
  expect(a.styr.toast?.text).toContain("could not confirm");
  expect(JSON.parse(record()!).attempt.uuid).toBe(uuid);
  expect(a.drafts.new).toBe(request.text);
  expect(a.pictures.new).toEqual([gif]);
  threads.set(uuid, { ...request, ...draft, uuid: outgoing });
  expect(await (await boot()).submit()).toBe(true);
  expect(ids()).toEqual([uuid, uuid, uuid]);
  expect(record()).toBeUndefined();
  expect(links()).toHaveLength(0);
});

test("identical content belonging to another withdrawal cannot retire the first message", async () => {
  answer = "lost";
  await (await boot()).submit();
  const b = await boot();
  const uuid = crypto.randomUUID();
  await b.prepareWithdrawal("thread-0", { text: request.text, images: [gif], uuid });
  await b.settleWithdrawal("thread-0", uuid, true);
  answer = "ok";
  withdrawn = true;
  const w = await boot();
  expect(await w.submit()).toBe(false);
  expect(w.drafts.new).toBe(request.text);
  expect(w.pictures.new).toEqual([gif]);
});

test("an unreadable replacement receipt keeps one retryable draft until the server confirms the take-back", async () => {
  answer = "lost";
  await (await boot()).submit();
  const id = "thread-0";
  const replacement = crypto.randomUUID();
  const retry = async (result: Response) => {
    const w = await boot();
    vi.mocked(fetch)
      .mockResolvedValueOnce(Response.json({ id, replacement }))
      .mockResolvedValueOnce(Response.json({ withdrawn: false, replacement }))
      .mockResolvedValueOnce(result);
    expect(await w.submit()).toBe(false);
    expect(fetch).toHaveBeenLastCalledWith(expect.stringContaining(`/threads/${id}/withdraw?uuid=${replacement}`), expect.anything());
    expect(w.drafts.new).toBe(request.text);
    expect(w.pictures.new).toEqual([gif]);
    return w.styr.toast?.text;
  };
  expect(await retry(Response.json({}))).toContain("could not confirm");
  expect(JSON.parse(record()!).attempt.uuid).toBe(ids()[0]);
  expect(await retry(Response.json({ withdrawn: true }))).toContain("already took this message back");
  expect(JSON.parse(record()!).attempt).toBeUndefined();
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
  expect(w.styr.toast?.text).toContain("Check the original thread");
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
  const sent = w.submit({ model: "sonnet" });
  if (edits) await w.keep("new", "next", [gif]);
  expect(await sent).toBe(true);
  expect(w.styr.toast?.text).toContain("Settings changed");
  if (edits) expect(w.styr.toast?.text).toContain("saved separately");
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
