import { expect, test, vi } from "vitest";

test("a failed row during cancellation is not a final withdrawal result", async () => {
  const values = new Map<string,string>();
  vi.stubGlobal("localStorage", {
    setItem(key: string, value: string) { values.set(key, value); },
    removeItem(key: string) { values.delete(key); },
    getItem(key: string) { return values.get(key) ?? null; },
  });
  const d = await import("./drafts.svelte");
  await d.openDrafts("test-server");
  const b = { uuid: "b", text: "B", images: [{ media: "image/png", data: "Yg==" }] };
  d.keep("a", "C");
  expect(d.prepareWithdrawal("a", b)).toBe(true);
  await d.reconcileWithdrawals("a", [{ ...b, id: 1, ts: 1, images: [2], kind: "user", status: "failed" }], async () => { throw new Error("still in history"); });
  expect(d.hasWithdrawals("a")).toBe(true);
  expect(d.drafts.a).toBe("C");
  vi.unstubAllGlobals();
});
