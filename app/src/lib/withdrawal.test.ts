import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";

const b = { uuid: "b", text: "B", images: [{ media: "image/png", data: "Yg==" }] };
const c = [{ media: "image/gif", data: "Yw==" }];
const yes = async () => true;

beforeEach(() => {
  vi.stubGlobal("navigator", { locks: { request: (_: string, commit: () => boolean) => commit() } });
  vi.stubGlobal("localStorage", memoryStore());
  vi.stubGlobal("sessionStorage", memoryStore());
});
function memoryStore() {
  const values: Record<string, string> = {};
  return Object.assign(values, {
    setItem(key: string, value: string) { values[key] = value; },
    removeItem(key: string) { delete values[key]; },
    getItem(key: string) { return values[key] ?? null; },
  });
}
afterEach(() => vi.unstubAllGlobals());

async function boot(token = "test-server") {
  vi.resetModules();
  const d = await duringTest(import("./drafts.svelte"));
  await duringTest(d.openDrafts(token));
  return d;
}

test("a failed row while cancellation is underway is not a final withdrawal result", async () => {
  const d = await boot();
  await d.keep("a", "C", c);
  expect(await d.prepareWithdrawal("a", b)).toBe(true);
  await d.reconcileWithdrawals("a", [{ ...b, id: 1, ts: 1, images: [2], kind: "user", status: "failed" }], async () => {
    throw new Error("still in history");
  });
  expect(d.hasWithdrawals("a")).toBe(true);
  expect(d.drafts.a).toBe("C");
  await Promise.all([d.reconcileWithdrawals("a", [], yes), d.reconcileWithdrawals("a", [], yes)]);
  expect(d.drafts.a).toBe("B\nC");
  expect(d.pictures.a).toEqual([...b.images, ...c]);
  expect(d.hasWithdrawals("a")).toBe(false);
});

test("recovery requires the same server and thread, keeps later edits, and clears after discard", async () => {
  const d = await boot();
  await d.prepareWithdrawal("a", b);
  await d.keep("a", "C", c);
  expect(Object.keys(localStorage).some(k => k.includes("test-server"))).toBe(false);
  const other = await boot("another-server");
  expect(other.hasWithdrawals("a")).toBe(false);
  expect(other.drafts.a).toBeUndefined();
  const resumed = await boot();
  await resumed.reconcileWithdrawals("another-thread", [], yes);
  expect(resumed.drafts.a).toBe("C");
  await resumed.reconcileWithdrawals("a", [], yes);
  const final = await boot();
  expect(final.drafts.a).toBe("B\nC");
  expect(final.pictures.a).toEqual([...b.images, ...c]);
  expect(final.hasWithdrawals("a")).toBe(false);
  await final.keep("a", "");
  expect(Object.keys(localStorage).some(k => k.startsWith("thread-draft:"))).toBe(false);
});

test("no receipt means no copy in the composer after a retry replaced the UUID", async () => {
  const d = await boot();
  await d.keep("a", "C", c);
  await d.prepareWithdrawal("a", b);
  await expect(d.reconcileWithdrawals("a", [], async () => { throw Error("offline"); })).rejects.toThrow("offline");
  expect(d.hasWithdrawals("a")).toBe(true);
  await d.reconcileWithdrawals("a", [], async () => false);
  expect(d.hasWithdrawals("a")).toBe(false);
  expect(d.drafts.a).toBe("C");
  expect(d.pictures.a).toEqual(c);
});

test("a full store keeps an interrupted first message until the draft can be saved", async () => {
  const first = await boot();
  await first.beginCreation("B", b.images, []);
  await first.keep("new", "C", c);
  const original = Object.keys(localStorage).find(k => k.endsWith(":new"))!;
  const before = localStorage.getItem(original);
  const save = localStorage.setItem;
  localStorage.setItem = () => { throw Error("full"); };
  expect((await boot("other")).drafts.new).toBeUndefined();
  const d = await boot();
  expect(d.drafts.new).toBe("B\nC");
  expect(await d.keep("new", "changed")).toBe(false);
  expect(localStorage.getItem(original)).toBe(before);
  localStorage.setItem = save;
  const again = await boot();
  await again.keep("new", again.drafts.new, again.pictures.new);
  expect(JSON.parse(localStorage.getItem(original)!).creating).toBeUndefined();
  expect((await boot()).drafts.new).toBe("B\nC");
});
test("a second click after losing both receipt and history cannot discard the pending copy", async () => {
  const d = await boot();
  const { styr } = await duringTest(import("./styr.svelte"));
  vi.stubGlobal("window", { setTimeout: () => 0 });
  const row = { ...b, id: 1, ts: 1, images: [], kind: "user", status: "queued" } as const;
  const fetch = vi.fn()
    .mockResolvedValueOnce(Response.json({ withdrawn: false }))
    .mockRejectedValueOnce(Error("lost"))
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce(Response.json({ withdrawn: true }))
    .mockResolvedValueOnce(Response.json({ rev: 5, items: [] }));
  vi.stubGlobal("fetch", fetch);
  await styr.withdraw("a", { ...row, images: [] });
  expect(d.hasWithdrawals("a")).toBe(true);
  await styr.withdraw("a", { ...row, images: [] });
  await vi.waitFor(() => expect(d.drafts.a).toBe("B"));
  expect(fetch.mock.calls.filter(([, options]) => options.method === "POST")).toHaveLength(1);
  expect(d.hasWithdrawals("a")).toBe(false);
});
test("an older server without receipts cannot receive a destructive request", async () => {
  const d = await boot();
  const { styr } = await duringTest(import("./styr.svelte"));
  vi.stubGlobal("window", { setTimeout: () => 0 });
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({}, { status: 405 }));
  vi.stubGlobal("fetch", fetch);
  await d.keep("a", "C", c);
  await styr.withdraw("a", { ...b, id: 1, ts: 1, images: [], kind: "user", status: "queued" });
  expect(fetch.mock.calls.map(([, options]) => options.method)).toEqual(["GET"]);
  expect(d.drafts.a).toBe("C");
  expect(d.pictures.a).toEqual(c);
});
test("a stale second window cannot replace a pending withdrawal or the restored draft", async () => {
  const first = await boot();
  await first.keep("a", "C", c);
  const stale = await boot();
  await first.prepareWithdrawal("a", b);
  expect(await stale.keep("a", "foreign", [])).toBe(false);
  const resumed = await boot();
  expect(resumed.hasWithdrawals("a")).toBe(true);
  await resumed.reconcileWithdrawals("a", [], yes);
  expect(await stale.keep("a", "")).toBe(false);
  const after = await boot();
  expect(after.drafts.a).toBe("B\nC");
  expect(after.pictures.a).toEqual([...b.images, ...c]);
});

test("unknown legacy ownership is never guessed, migrated or cleared", async () => {
  localStorage.setItem("creating", "unknown first");
  localStorage.setItem("draft:new", "unknown new");
  localStorage.setItem("draft:a", "unknown thread");
  const d = await boot();
  expect(d.drafts.new).toBeUndefined();
  expect(d.drafts.a).toBeUndefined();
  await d.keep("a", "owned");
  await d.keep("new", "owned new", c);
  const other = await boot("another-server");
  expect(other.drafts.new).toBeUndefined();
  expect(other.drafts.a).toBeUndefined();
  expect(other.pictures.new).toBeUndefined();
  expect(localStorage.getItem("creating")).toBe("unknown first");
  expect(localStorage.getItem("draft:new")).toBe("unknown new");
  expect(localStorage.getItem("draft:a")).toBe("unknown thread");
});
test("a second first send cannot replace an in-flight creation, and edits during handoff survive", async () => {
  const d = await boot();
  const { styr } = await duringTest(import("./styr.svelte"));
  vi.stubGlobal("window", { setTimeout: () => 0 });
  let release!: () => void;
  const gate = new Promise<void>(resolve => release = resolve);
  let holding = false;
  vi.stubGlobal("navigator", { locks: { request: async (key: string, commit: () => boolean) => {
    if (key.endsWith(":created")) {
      holding = true;
      await gate;
    }
    return commit();
  } } });
  let accepted!: (r: Response) => void;
  const fetch = vi.fn().mockReturnValueOnce(new Promise<Response>(resolve => accepted = resolve))
    .mockImplementation(async () => {
      const first = JSON.parse(fetch.mock.calls[0][1].body);
      return Response.json({ rev: 1, items: [{ ...first, kind: "user" }] });
    });
  vi.stubGlobal("fetch", fetch);
  const started = styr.create("/tmp/example", "A", [], null, null);
  await vi.waitFor(() => expect(fetch).toHaveBeenCalledOnce());
  expect(await styr.create("/tmp/example", "B", [], null, null)).toBe(false);
  await d.keep("new", "C", c);
  accepted(Response.json({ id: "created" }));
  await vi.waitFor(() => expect(holding).toBe(true));
  await d.keep("new", "D", b.images);
  release();
  expect(await started).toBe(true);
  const after = await boot();
  expect(after.drafts.created).toBe("D");
  expect(after.pictures.created).toEqual(b.images);
  expect(after.drafts.new).toBeUndefined();
});

const queued = { ...b, id: 1, ts: 1, images: [], kind: "user", status: "queued" } as const;
const tick = () => new Promise(resolve => setTimeout(resolve));

/** A second window with a saved pending copy. The test answers every thread read and receipt itself. */
async function secondWindow() {
  const first = await boot();
  await first.keep("a", "C", c);
  await first.prepareWithdrawal("a", b);
  const d = await boot();
  const { styr } = await duringTest(import("./styr.svelte"));
  vi.stubGlobal("window", { setTimeout: () => 0 });
  const reads: ((body: object) => void)[] = [];
  const receipt = vi.fn(() => ({ withdrawn: false }));
  vi.stubGlobal("fetch", vi.fn(async (url: string) => {
    if (url.endsWith("/api/state")) return Response.json({ threads: [{ id: "a", title: "a", state: "idle", updated: 1 }], folders: [], limit: null, claude: true });
    if (url.includes("/withdraw?")) return Response.json(receipt());
    return new Promise<Response>(resolve => reads.push(body => resolve(Response.json(body))));
  }));
  await styr.load();
  styr.open("a");
  await vi.waitFor(() => expect(reads).toHaveLength(1));
  return { d, styr, reads, receipt };
}

test("half of a move buffered during a read cannot clear the saved copy", async () => {
  const { d, styr, reads, receipt } = await secondWindow();
  styr.hear({ t: "drop", thread: "a", rev: 6, id: 1 });
  reads[0]({ rev: 5, items: [queued] });
  await vi.waitFor(() => expect(reads).toHaveLength(2));
  await tick();
  expect(receipt).not.toHaveBeenCalled();
  expect(d.hasWithdrawals("a")).toBe(true);

  // The second half arrives late. The server's own withdrawal is still waiting on the engine.
  const moved = { ...queued, id: 2, status: "failed" } as const;
  styr.hear({ t: "item", thread: "a", rev: 7, item: { ...moved, images: [] } });
  reads[1]({ rev: 7, items: [moved] });
  await vi.waitFor(() => expect(styr.talks.a.rev).toBe(7));
  await tick();
  expect(reads).toHaveLength(2);
  expect(receipt).not.toHaveBeenCalled();
  expect(d.hasWithdrawals("a")).toBe(true);

  // Now it commits, which earns the receipt.
  receipt.mockReturnValue({ withdrawn: true });
  styr.hear({ t: "drop", thread: "a", rev: 8, id: 2 });
  await vi.waitFor(() => expect(reads).toHaveLength(3));
  reads[2]({ rev: 8, items: [] });
  await vi.waitFor(() => expect(d.hasWithdrawals("a")).toBe(false));
  expect(d.drafts.a).toBe("B\nC");
  expect(d.pictures.a).toEqual([...b.images, ...c]);
});

test("a move and withdrawal buffered during one read are restored once after a fresh read", async () => {
  const { d, styr, reads, receipt } = await secondWindow();
  receipt.mockReturnValue({ withdrawn: true });
  styr.hear({ t: "drop", thread: "a", rev: 6, id: 1 });
  styr.hear({ t: "item", thread: "a", rev: 7, item: { ...queued, id: 2, status: "failed", images: [] } });
  styr.hear({ t: "drop", thread: "a", rev: 8, id: 2 });
  reads[0]({ rev: 5, items: [queued] });
  await vi.waitFor(() => expect(reads).toHaveLength(2));
  reads[1]({ rev: 8, items: [] });
  await vi.waitFor(() => expect(d.hasWithdrawals("a")).toBe(false));
  await tick();
  expect(reads).toHaveLength(2);
  expect(d.drafts.a).toBe("B\nC");
  expect(d.pictures.a).toEqual([...b.images, ...c]);
  expect((await boot()).drafts.a).toBe("B\nC");
});

test("drops already in the snapshot or of other messages need no further read", async () => {
  const { d, styr, reads } = await secondWindow();
  const other = { ...queued, id: 3, uuid: "other" };
  styr.hear({ t: "drop", thread: "a", rev: 5, id: 1 });
  styr.hear({ t: "drop", thread: "a", rev: 6, id: 3 });
  reads[0]({ rev: 5, items: [{ ...queued, id: 2 }, other] });
  await vi.waitFor(() => expect(styr.talks.a?.rev).toBe(6));
  await tick();
  expect(reads).toHaveLength(1);
  expect(d.hasWithdrawals("a")).toBe(true);
});

test("a gap after a follow-up read for a drop is still retried once", async () => {
  const { d, styr, reads } = await secondWindow();
  styr.hear({ t: "drop", thread: "a", rev: 6, id: 1 });
  reads[0]({ rev: 5, items: [queued] });
  await vi.waitFor(() => expect(reads).toHaveLength(2));
  styr.hear({ t: "drop", thread: "a", rev: 9, id: 9 });
  reads[1]({ rev: 7, items: [{ ...queued, id: 2 }] });
  await vi.waitFor(() => expect(reads).toHaveLength(3));
  reads[2]({ rev: 9, items: [{ ...queued, id: 2, status: "read" }] });
  await vi.waitFor(() => expect(d.hasWithdrawals("a")).toBe(false));
  expect(d.drafts.a).toBe("C");
});

test.each([false, true])("a stale reconcile leaves a newer pending copy of the same message, receipt %s", async withdrawn => {
  const d = await boot();
  await d.keep("a", "C", c);
  await d.prepareWithdrawal("a", b);
  // The newer copy gets the lock after the stale result was checked, but before it is written.
  const newer = { ...b, text: "newer" };
  let first = true;
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => boolean) => {
    if (first) {
      first = false;
      expect(await d.prepareWithdrawal("a", newer)).toBe(true);
    }
    return commit();
  } } });
  expect(await d.reconcileWithdrawals("a", [], async () => withdrawn)).toBe(true);
  expect(d.hasWithdrawals("a")).toBe(true);
  expect(d.drafts.a).toBe("C");
  const resumed = await boot();
  await resumed.reconcileWithdrawals("a", [], yes);
  expect(resumed.drafts.a).toBe("newer\nC");
});

test("a second revision gap stops even when the missing update concerns a pending withdrawal", async () => {
  const { d, styr, reads, receipt } = await secondWindow();
  styr.hear({ t: "drop", thread: "a", rev: 8, id: 1 });
  reads[0]({ rev: 5, items: [queued] });
  await vi.waitFor(() => expect(reads).toHaveLength(2));
  styr.hear({ t: "drop", thread: "a", rev: 11, id: 2 });
  reads[1]({ rev: 9, items: [{ ...queued, id: 2, status: "failed" }] });
  await vi.waitFor(() => expect(styr.toast?.text).toContain("out of sync"));
  expect(reads).toHaveLength(2);
  expect(styr.talks.a).toBeUndefined();
  expect(receipt).not.toHaveBeenCalled();
  expect(d.hasWithdrawals("a")).toBe(true);
});

test("a contiguous drop on the retry still gets a fresh snapshot", async () => {
  const { d, styr, reads, receipt } = await secondWindow();
  receipt.mockReturnValue({ withdrawn: true });
  styr.hear({ t: "drop", thread: "a", rev: 8, id: 1 });
  reads[0]({ rev: 5, items: [queued] });
  await vi.waitFor(() => expect(reads).toHaveLength(2));
  styr.hear({ t: "drop", thread: "a", rev: 10, id: 2 });
  reads[1]({ rev: 9, items: [{ ...queued, id: 2, status: "failed" }] });
  await vi.waitFor(() => expect(reads).toHaveLength(3));
  reads[2]({ rev: 10, items: [] });
  await vi.waitFor(() => expect(d.drafts.a).toBe("B\nC"));
  expect(receipt).toHaveBeenCalledTimes(1);
  expect(d.pictures.a).toEqual([...b.images, ...c]);
  expect(d.hasWithdrawals("a")).toBe(false);
});

test.each([
  { rev: -1, items: [] },
  { rev: 5, items: [{ ...queued, uuid: undefined }] },
  { rev: 5, items: [{ ...queued, uuid: " \t " }] },
  { rev: 5, items: [{ ...queued, uuid: " 0a55f465-4d81-46f2-b52f-411808e1f44a" }] },
  { rev: 5, items: null },
])("invalid history cannot settle a withdrawal ($rev, $items)", async history => {
  const { d, styr, reads, receipt } = await secondWindow();
  reads[0](history);
  await tick();
  expect(receipt).not.toHaveBeenCalled();
  expect(styr.talks.a).toBeUndefined();
  expect(d.hasWithdrawals("a")).toBe(true);
  expect(d.drafts.a).toBe("C");
  expect(styr.toast?.text).toContain("Incomplete thread history");
});

test("an edit waiting for its lock resumes only for its server and keeps pending withdrawals", async () => {
  const d = await boot();
  await d.prepareWithdrawal("a", b);
  const locks = navigator.locks;
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void d.keep("a", "C", c);
  d.checkpointDrafts();
  vi.stubGlobal("navigator", { locks });
  const other = await boot("another-server");
  expect(other.drafts.a).toBeUndefined();
  expect(other.pictures.a).toBeUndefined();
  const resumed = await boot();
  expect(resumed.drafts.a).toBe("C");
  expect(resumed.hasWithdrawals("a")).toBe(true);
  await resumed.reconcileWithdrawals("a", [], yes);
  const after = await boot();
  expect(after.drafts.a).toBe("B\nC");
  expect(after.pictures.a).toEqual([...b.images, ...c]);
  expect(after.hasWithdrawals("a")).toBe(false);
});

test("two acknowledged edits based on the same saved revision survive a delayed storage update", async () => {
  const a = await boot();
  await a.keep("a", "base", c);
  const key = Object.keys(localStorage).find(k => k.endsWith(":a"))!;
  const base = localStorage.getItem(key)!;
  const other = await boot();
  expect(await a.keep("a", "mine", b.images)).toBe(true);
  localStorage.setItem(key, base);
  expect(await other.keep("a", "theirs", c)).toBe(true);
  a.checkpointDrafts();
  const resumed = await boot();
  expect(resumed.drafts.a).toBe("theirs");
  expect(resumed.pictures.a).toEqual(c);
  expect(resumed.localCopies.a).toEqual({ text: "mine", images: b.images });
});

test("a newer write from another window beats a reload checkpoint", async () => {
  const first = await boot();
  await first.keep("a", "old");
  const second = await boot();
  const locks = navigator.locks;
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void first.keep("a", "stale");
  first.checkpointDrafts();
  vi.stubGlobal("navigator", { locks });
  await second.keep("a", "new", c);
  const resumed = await boot();
  expect(resumed.drafts.a).toBe("new");
  expect(resumed.pictures.a).toEqual(c);
  expect(resumed.interrupted.a).toMatchObject({ text: "stale", images: [] });
  expect((await boot()).interrupted.a?.text).toBe("stale");
  resumed.dismissCopy("a", true);
  expect((await boot()).interrupted.a).toBeUndefined();
});

test("a pending edit reuses a saved attachment instead of storing its bytes twice", async () => {
  const d = await boot();
  await d.keep("a", "old", c);
  const locks = navigator.locks;
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void d.keep("a", "last", [...c, ...b.images]);
  d.checkpointDrafts();
  const key = Object.keys(sessionStorage).find(key => key.startsWith("thread-draft:"))!;
  expect(sessionStorage.getItem(key)).not.toContain(c[0].data);
  expect(sessionStorage.getItem(key)).not.toContain("old");
  vi.stubGlobal("navigator", { locks });
  const resumed = await boot();
  expect(resumed.drafts.a).toBe("last");
  expect(resumed.pictures.a).toEqual([...c, ...b.images]);
});

test("an empty draft under quota pressure never clears a newer revision in another window", async () => {
  const d = await boot();
  await d.keep("a", "sent");
  const other = await boot();
  const locks = navigator.locks;
  const state = { state: { unrelated: true }, replaceState(value: object) { Object.assign(this, { state: value }); } };
  vi.stubGlobal("history", state);
  sessionStorage.setItem = () => { throw Error("full"); };
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void d.keep("a", "");
  d.checkpointDrafts();
  expect(state.state.unrelated).toBe(true);
  vi.stubGlobal("navigator", { locks });
  await other.keep("a", "a newer edit");
  await other.keep("a", "sent");
  expect((await boot()).drafts.a).toBe("sent");
});

test("a later edit in this tab takes priority over an empty draft marker", async () => {
  const d = await boot();
  await d.keep("a", "old", c);
  const locks = navigator.locks;
  vi.stubGlobal("history", { state: null, replaceState(value: object) { Object.assign(this, { state: value }); } });
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void d.keep("a", "");
  void d.keep("a", "replacement", b.images);
  d.checkpointDrafts();
  vi.stubGlobal("navigator", { locks });
  const after = await boot();
  expect(after.drafts.a).toBe("replacement");
  expect(after.pictures.a).toEqual(b.images);
});

test("a partial image checkpoint can be copied but never replaces a newer draft", async () => {
  const d = await boot();
  await d.keep("a", "saved", c);
  const other = await boot();
  const locks = navigator.locks;
  const store = sessionStorage.setItem;
  sessionStorage.setItem = (key, value) => {
    if (JSON.parse(value).images) throw new Error("full");
    store(key, value);
  };
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void d.keep("a", "unsaved", b.images);
  d.checkpointDrafts();
  vi.stubGlobal("navigator", { locks });
  await other.keep("a", "newer", c);
  expect((await boot("other-server")).incomplete.a).toBeUndefined();
  const resumed = await boot();
  expect(resumed.incomplete.a).toBe("unsaved");
  expect(resumed.drafts.a).toBe("newer");
  expect(resumed.pictures.a).toEqual(c);
  resumed.dismissIncomplete("a");
  const after = await boot();
  expect(after.incomplete.a).toBeUndefined();
  expect(after.drafts.a).toBe("newer");
});

test("a second confirmed first send has no unsaved draft when the other window already cleared it", async () => {
  const first = await boot();
  await first.keep("new", "start");
  await first.beginCreation("start", [], []);
  const second = await boot();
  first.endCreation(true);
  await first.keep("new", "");
  await second.keep("new", "");
  expect(await second.transferNewDraft("a")).toBe("done");
});

test("a new edit under an incomplete checkpoint cannot replace the earlier warning", async () => {
  const d = await boot();
  await d.keep("a", "saved");
  const key = Object.keys(localStorage).find(k => k.endsWith(":a"))!;
  sessionStorage.setItem(key, JSON.stringify({ text: "earlier", incomplete: true }));
  const again = await boot();
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  void again.keep("a", "new local edit", c);
  again.checkpointDrafts();
  const after = await boot();
  expect(after.incomplete.a).toBe("earlier");
  expect(after.localCopies.a).toMatchObject({ text: "new local edit", images: c });
  expect(after.drafts.a).toBe("saved");
});

test("a conflict with one unavailable picture still offers the others", async () => {
  const d = await boot();
  await d.keep("a", "saved");
  const key = Object.keys(localStorage).find(k => k.endsWith(":a"))!.replace(/:a$/, ":copy:a");
  sessionStorage.setItem(key, JSON.stringify({ text: "recover", images: [...c, { media: "image/png", data: { picture: crypto.randomUUID() } }] }));
  const after = await boot();
  expect(after.localCopies.a).toEqual({ text: "recover", images: c, missing: true });
  expect(after.drafts.a).toBe("saved");
});

test("two incomplete edits retain distinct text when no image can be stored", async () => {
  const d = await boot();
  await d.keep("a", "saved");
  const key = Object.keys(localStorage).find(k => k.endsWith(":a"))!;
  sessionStorage.setItem(key, JSON.stringify({ text: "earlier", incomplete: true }));
  const again = await boot();
  vi.stubGlobal("navigator", { locks: { request: () => new Promise(() => {}) } });
  const put = sessionStorage.setItem;
  sessionStorage.setItem = (key, raw) => {
    if (JSON.parse(raw).images) throw new Error("full");
    put(key, raw);
  };
  void again.keep("a", "newer", c);
  again.checkpointDrafts();
  const after = await boot();
  expect(after.incomplete.a).toBe("earlier");
  expect(after.localCopies.a).toMatchObject({ text: "newer", missing: true, images: [] });
  expect(after.drafts.a).toBe("saved");
});

test("a later save retires only the checkpoint that was actually resumed", async () => {
  const d = await boot();
  await d.keep("a", "saved");
  const key = Object.keys(localStorage).find(k => k.endsWith(":a"))!;
  const revision = JSON.parse(localStorage.getItem(key)!).revision;
  const raw = JSON.stringify({ revision, text: "pending", images: [] });
  const put = localStorage.setItem;
  for (const replace of [true, false]) {
    sessionStorage.setItem(key, raw);
    localStorage.setItem = () => { throw new Error("full"); };
    const again = await boot();
    expect(again.drafts.a).toBe("pending");
    localStorage.setItem = put;
    const newer = JSON.stringify({ revision, text: "even newer", images: [] });
    if (replace) sessionStorage.setItem(key, newer);
    expect(await again.keep("a", "finished")).toBe(true);
    expect(sessionStorage.getItem(key)).toBe(replace ? newer : null);
    localStorage.setItem(key, JSON.stringify({ revision, text: "saved", images: [], pending: [] }));
  }
});
