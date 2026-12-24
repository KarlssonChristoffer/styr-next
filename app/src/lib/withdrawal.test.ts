import { afterEach, beforeEach, expect, test, vi } from "vitest";

const b = { uuid: "b", text: "B", images: [{ media: "image/png", data: "Yg==" }] };
const c = [{ media: "image/gif", data: "Yw==" }];
const yes = async () => true;

beforeEach(() => {
  const values: Record<string, string> = {};
  vi.stubGlobal("localStorage", Object.assign(values, {
    setItem(key: string, value: string) { values[key] = value; },
    removeItem(key: string) { delete values[key]; },
    getItem(key: string) { return values[key] ?? null; },
  }));
});
afterEach(() => vi.unstubAllGlobals());

async function boot(token = "test-server") {
  vi.resetModules();
  const d = await import("./drafts.svelte");
  await d.openDrafts(token);
  return d;
}

test("a failed row while cancellation is underway is not a final withdrawal result", async () => {
  const d = await boot();
  d.keep("a", "C", c);
  expect(d.prepareWithdrawal("a", b)).toBe(true);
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
  d.prepareWithdrawal("a", b);
  d.keep("a", "C", c);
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
  final.keep("a", "");
  expect(Object.keys(localStorage).some(k => k.startsWith("thread-draft:"))).toBe(false);
});

test("no receipt means no copy in the composer after a retry replaced the UUID", async () => {
  const d = await boot();
  d.keep("a", "C", c);
  d.prepareWithdrawal("a", b);
  await expect(d.reconcileWithdrawals("a", [], async () => { throw Error("offline"); })).rejects.toThrow("offline");
  expect(d.hasWithdrawals("a")).toBe(true);
  await d.reconcileWithdrawals("a", [], async () => false);
  expect(d.hasWithdrawals("a")).toBe(false);
  expect(d.drafts.a).toBe("C");
  expect(d.pictures.a).toEqual(c);
});

test("a full store keeps an interrupted first message until the draft can be saved", async () => {
  localStorage.setItem("creating", "B");
  localStorage.setItem("draft:new", "C");
  const save = localStorage.setItem;
  localStorage.setItem = () => { throw Error("full"); };
  const d = await boot();
  expect(localStorage.getItem("creating")).toBe("B");
  localStorage.setItem = save;
  d.keep("new", d.drafts.new);
  expect(localStorage.getItem("creating")).toBeNull();
  expect((await boot()).drafts.new).toBe("B\nC");
});
test("a second click after losing both receipt and history cannot discard the pending copy", async () => {
  const d = await boot();
  const { styr } = await import("./styr.svelte");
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
  const { styr } = await import("./styr.svelte");
  vi.stubGlobal("window", { setTimeout: () => 0 });
  const fetch = vi.fn(async (_url: string, _init: RequestInit) => Response.json({}, { status: 405 }));
  vi.stubGlobal("fetch", fetch);
  d.keep("a", "C", c);
  await styr.withdraw("a", { ...b, id: 1, ts: 1, images: [], kind: "user", status: "queued" });
  expect(fetch.mock.calls.map(([, options]) => options.method)).toEqual(["GET"]);
  expect(d.drafts.a).toBe("C");
  expect(d.pictures.a).toEqual(c);
});
