import { expect, test, vi } from "vitest";
import type { UserItem } from "./types";
import { Undo, summary, type Point } from "./undo.svelte";

const point = (id: string, more: Partial<Point> = {}): Point => ({ id, uuid: "m" + id, at: 1, missing: null, back: false, to: null, done: false, note: null, ...more });
const told = (...points: Point[]) => ({ offered: true, why: null, points });
const message = (n: number): UserItem => ({ id: n, uuid: "m" + n, kind: "user", status: "read", text: "", images: [], ts: 0 });

function later<T>() {
  let ok!: (value: T) => void;
  return { answer: new Promise<T>((yes) => (ok = yes)), ok };
}

test("an older server is never asked and nothing is shown", async () => {
  const call = vi.fn();
  const undo = new Undo(call);
  undo.start(false);
  await undo.load("t");
  expect(call).not.toHaveBeenCalled();
  expect(undo.marks("t", [message(1)]).size).toBe(0);
});

test("what was told while the answer was on its way is newer than the answer", async () => {
  const { answer, ok } = later();
  const undo = new Undo(() => answer);
  undo.start(true);
  const loading = undo.load("t");
  undo.hear("t", told(point("1"), point("2")));
  ok(told(point("1")));
  await loading;
  expect(undo.threads.t.points).toHaveLength(2);
});

test("an answer from before the line broke is thrown away", async () => {
  const { answer, ok } = later();
  const undo = new Undo(() => answer);
  undo.start(true);
  const loading = undo.load("t");
  undo.start(true);
  ok(told(point("1")));
  await loading;
  expect(undo.threads.t).toBeUndefined();
});

test("each message has its undo point, says why it has none, or is older than all of them", () => {
  const undo = new Undo(vi.fn());
  undo.start(true);
  undo.hear("t", told(point("2"), point("3", { missing: "The disk is full." }), point("5")));
  const all = [1, 2, 3, 4, 5].map(message);
  expect(all.map((m) => undo.marks("t", all).get(m.id))).toEqual([
    undefined,
    { point: "2" },
    { why: "The disk is full." },
    { why: "Styr has no saved files from before this message." },
    { point: "5" },
  ]);
  // Sent again, so the newest one counts.
  undo.hear("t", told(point("2"), point("6", { uuid: "m2" })));
  expect(undo.marks("t", all).get(2)).toEqual({ point: "6" });
});

test("the user's own folder has no undo at any message", () => {
  const undo = new Undo(vi.fn());
  undo.start(true);
  undo.hear("t", { offered: false, why: "Undo needs a separate copy.", points: [] });
  expect(undo.marks("t", [message(1)]).size).toBe(0);
  expect(undo.why("t")).toBe("Undo needs a separate copy.");
});

test("a note leads to the point just before it, and only the last cut off one is told about", () => {
  const undo = new Undo(vi.fn());
  undo.start(true);
  const cut = point("3", { uuid: null, back: true, to: "1" });
  undo.hear("t", told(point("1"), point("2", { uuid: null, back: true, to: "1", done: true, note: 77 }), cut));
  expect(undo.after("t", 77)).toBe("2");
  expect(undo.after("t", 78)).toBeUndefined();
  expect(undo.cut("t")).toEqual(cut);
  undo.hear("t", told(point("1"), { ...cut, done: true, note: 79 }));
  expect(undo.cut("t")).toBeUndefined();
});

test("the yes carries exactly what was looked at, and a refusal stays to be read", async () => {
  const look = { files: [{ what: "change", path: "a" }], kept: [], commits: 0, moved: false, seen: "abc" };
  const call = vi.fn(async (method: string, _path: string, _body?: unknown): Promise<any> => {
    if (method === "POST") throw new Error("The files have changed since you looked.");
    return look;
  });
  const undo = new Undo(call);
  undo.start(true);
  await undo.look("t", "1", "words");
  expect(undo.looking?.look).toEqual(look);
  expect(await undo.yes()).toBe(false);
  expect(call).toHaveBeenLastCalledWith("POST", "/api/threads/t/undo/1", { seen: "abc" });
  expect(undo.looking).toMatchObject({ error: "The files have changed since you looked.", look: null, busy: false });
});

test("a look that was closed or replaced does not come back", async () => {
  const first = later<any>();
  const call = vi.fn().mockReturnValueOnce(first.answer).mockResolvedValueOnce({ files: [], kept: [], commits: 0, moved: false, seen: "2" }).mockResolvedValue(told());
  const undo = new Undo(call);
  undo.start(true);
  const one = undo.look("t", "1", "one");
  await undo.look("t", "2", "two");
  first.ok({ files: [], kept: [], commits: 0, moved: false, seen: "1" });
  await one;
  expect(undo.looking).toMatchObject({ point: "2", look: { seen: "2" } });
  undo.close();
  expect(undo.looking).toBeNull();
});

test("says how many files", () => {
  expect(summary(1)).toBe("1 file");
  expect(summary(12)).toBe("12 files");
});
