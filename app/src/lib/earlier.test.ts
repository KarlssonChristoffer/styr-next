import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";

// What 0.2.0 and the first 0.3.0 kept, and what this version kept under a key the server has lost.
const picture = { media: "image/png", data: "Yg==" };
const LOST = "a".repeat(64), LIVE = "b".repeat(64);
const message = (uuid: string, text: string, images = [picture]) => ({ uuid, text, images, error: null });
let writes: string[] = [];

beforeEach(() => {
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => unknown) => commit() } });
  vi.stubGlobal("localStorage", memoryStore());
  vi.stubGlobal("sessionStorage", memoryStore());
  writes = [];
});
afterEach(() => vi.unstubAllGlobals());
function memoryStore() {
  const values: Record<string, string> = {};
  const hidden = (value: unknown) => ({ value, enumerable: false, configurable: true });
  return Object.defineProperties(values, {
    setItem: hidden((key: string, value: string) => { values[key] = value; writes.push("+" + key); }),
    removeItem: hidden((key: string) => { delete values[key]; writes.push("-" + key); }),
    getItem: hidden((key: string) => values[key] ?? null),
  });
}

/** Opens the window on a server with threads a and b. */
async function open(newKey = false) {
  vi.resetModules();
  const d = await duringTest(import("./drafts.svelte"));
  const o = await duringTest(import("./outbox"));
  const e = await duringTest(import("./earlier.svelte"));
  const scope = await duringTest(d.openDrafts("key"));
  const kept = o.restore(scope);
  const got = await duringTest(e.recover(scope, id => id === "a" || id === "b", newKey));
  return { d, e, o, scope, kept, ...got };
}
const old = () => Object.keys(localStorage).filter(k => /^(draft:|outgoing:|creating$)/.test(k)).sort();

test("a thread's old draft and unsent message come back once, and the old copies go after the new ones are saved", async () => {
  localStorage.setItem("draft:a", "Mitt utkast");
  localStorage.setItem("outgoing:u", JSON.stringify({ thread: "b", message: message("u", "Aldrig framme") }));
  const { d, e, box, scope } = await open();
  expect(d.drafts.a).toBe("Mitt utkast");
  expect(box.b).toMatchObject([{ uuid: "u", text: "Aldrig framme", images: [picture], error: "Check the thread before trying again" }]);
  expect(e.found).toEqual({});
  expect(old()).toEqual([]);
  for (const [now, was] of [[`thread-draft:${scope}:a`, "draft:a"], [`server-outgoing:${scope}:u`, "outgoing:u"]]) {
    expect(writes.indexOf("+" + now)).toBeGreaterThan(-1);
    expect(writes.indexOf("+" + now)).toBeLessThan(writes.indexOf("-" + was));
  }
  const again = await open();
  expect(again.d.drafts.a).toBe("Mitt utkast");
  expect(again.kept.b).toHaveLength(1);
  expect(again.box).toEqual({});
});

test("closed between saving and letting go, it is still there once", async () => {
  const outgoing = JSON.stringify({ thread: "b", message: message("u", "Aldrig framme") });
  localStorage.setItem("draft:a", "Mitt utkast");
  localStorage.setItem("outgoing:u", outgoing);
  const first = await open();
  await first.d.keep("a", "Mitt utkast");
  localStorage.setItem("draft:a", "Mitt utkast");
  localStorage.setItem("outgoing:u", outgoing);
  const { d, e, kept, box } = await open();
  expect([d.drafts.a, kept.b.length, box, e.found, old()]).toEqual(["Mitt utkast", 1, {}, {}, []]);
});

test("a newer draft is kept and the old one shown beside it until the user chooses", async () => {
  const before = await open();
  await before.d.keep("a", "Nyare", [picture]);
  localStorage.setItem("draft:a", "Äldre");
  for (const use of [true, false]) {
    const { d, e } = await open();
    expect([d.drafts.a, old()]).toEqual(["Nyare", ["draft:a"]]);
    expect(e.found.a).toMatchObject([{ text: "Äldre", sent: false }]);
    if (use) continue;
    expect(await e.decide("a", e.found.a[0], false)).toBe(true);
    expect([d.drafts.a, d.pictures.a, e.found.a, old()]).toEqual(["Nyare", [picture], [], []]);
  }
  localStorage.setItem("draft:a", "Äldre");
  const { d, e } = await open();
  expect(await e.decide("a", e.found.a[0], true)).toBe(true);
  expect([d.drafts.a, d.pictures.a, old()]).toEqual(["Äldre\nNyare", [picture], []]);
});

test("what no thread can prove is shown and never put in a message box by itself", async () => {
  localStorage.setItem("creating", "Första");
  localStorage.setItem("draft:new", "Nästa");
  localStorage.setItem("draft:gone", "Okänd tråd");
  localStorage.setItem("outgoing:u", JSON.stringify({ thread: "gone", message: message("u", "Okänt meddelande") }));
  localStorage.setItem("outgoing:bad", "{");
  const all = old();
  const { d, e, box } = await open();
  expect([d.drafts.new, d.drafts.gone, box, old()]).toEqual([undefined, undefined, {}, all]);
  expect(e.found.new.map(f => [f.text, f.sent, f.images.length])).toEqual([["Första", true, 0], ["Nästa", false, 0], ["Okänd tråd", false, 0], ["Okänt meddelande", true, 1]]);
  expect(await e.decide("new", e.found.new[3], true)).toBe(true);
  expect([d.drafts.new, d.pictures.new]).toEqual(["Okänt meddelande", [picture]]);
  expect(old()).toEqual(all.filter(k => k !== "outgoing:u"));
});

test("when nothing can be saved the old copies stay and are shown", async () => {
  localStorage.setItem("draft:a", "Mitt utkast");
  localStorage.setItem("outgoing:u", JSON.stringify({ thread: "b", message: message("u", "Aldrig framme") }));
  const all = old();
  Object.defineProperty(localStorage, "setItem", { value: () => { throw Error("full"); } });
  const { d, e, box } = await open();
  expect([e.found.a[0].text, e.found.b[0].text, d.drafts.a, box, old()]).toEqual(["Mitt utkast", "Aldrig framme", undefined, {}, all]);
  expect(await e.decide("a", e.found.a[0], true)).toBe(false);
  expect([e.found.a.length, old()]).toEqual([1, all]);
});

test("an old message never writes over another under the same ID", async () => {
  const before = await open();
  before.o.remember("b", message("u", "Nyare"));
  localStorage.setItem("outgoing:u", JSON.stringify({ thread: "b", message: message("u", "Äldre") }));
  const { e, kept, box } = await open();
  expect([kept.b[0].text, box, e.found.b[0].text, old()]).toEqual(["Nyare", {}, "Äldre", ["outgoing:u"]]);
});

const draft = (text: string, more = {}) => JSON.stringify({ text, images: [picture], pending: [], revision: "r-" + text, ...more });

test("everything under a lost key comes back, with what waits for the server's word", async () => {
  const waiting = message("w", "Tas tillbaka");
  const answers = [{ request: "r", given: { q: "Mitt svar" }, own: ["q"] }];
  localStorage.setItem(`thread-draft:${LOST}:a`, draft("Under gamla nyckeln", { pending: [waiting], answers }));
  localStorage.setItem(`thread-draft:${LOST}:new`, draft("Nästa", { creating: message("", "Första"), attempt: { uuid: "x", digest: "y" } }));
  localStorage.setItem(`server-outgoing:${LOST}:s`, JSON.stringify({ thread: "b", at: 5, message: { ...message("u", "Aldrig framme"), slot: "s" } }));
  const { d, e, box, first } = await open(true);
  expect([d.drafts.a, d.pictures.a, d.drafts.new, d.pictures.new.length]).toEqual(["Under gamla nyckeln", [picture], "Första\nNästa", 2]);
  expect([d.hasWithdrawals("a", "w"), d.answersTo("a", "r"), first]).toEqual([true, answers[0], true]);
  expect(box.b).toMatchObject([{ uuid: "u", slot: "s", text: "Aldrig framme" }]);
  expect(e.found).toEqual({});
  expect(Object.keys(localStorage).filter(k => k.includes(LOST))).toEqual([]);
});

test("a choice about the text leaves what waits for the server's word in the thread", async () => {
  const before = await open();
  await before.d.keep("a", "Nyare");
  localStorage.setItem(`thread-draft:${LOST}:a`, draft("Äldre", { pending: [message("w", "Tas tillbaka")] }));
  const { d, e } = await open(true);
  expect(d.hasWithdrawals("a")).toBe(false);
  expect(await e.decide("a", e.found.a[0], false)).toBe(true);
  expect([d.drafts.a, d.hasWithdrawals("a", "w")]).toEqual(["Nyare", true]);
});

test("a draft that was already put in line under the lost key is not there twice", async () => {
  localStorage.setItem(`thread-draft:${LOST}:a`, draft("Skickat\n", { revision: "u" }));
  localStorage.setItem(`server-outgoing:${LOST}:u`, JSON.stringify({ thread: "a", at: 5, message: message("u", "Skickat") }));
  const { d, box } = await open(true);
  expect([d.drafts.a, box.a.length]).toEqual([undefined, 1]);
});

test("another server's records are left alone, unless this one has lost its key", async () => {
  localStorage.setItem(`thread-draft:${LIVE}:new`, draft("Någon annans"));
  localStorage.setItem(`thread-draft:${LIVE}:c`, draft("Någon annans tråd"));
  const before = JSON.stringify(localStorage);
  const { d, e } = await open();
  expect([d.drafts.new, e.found, JSON.stringify(localStorage)]).toEqual([undefined, {}, before]);
  const lost = await open(true);
  expect([lost.d.drafts.new, lost.e.found.new.map(f => f.text), JSON.stringify(localStorage)]).toEqual([undefined, ["Någon annans", "Någon annans tråd"], before]);
});

test("a copy of the database with a key of its own takes nothing from the server it was copied from", async () => {
  localStorage.setItem(`thread-draft:${LIVE}:a`, draft("Originalets utkast"));
  localStorage.setItem(`server-outgoing:${LIVE}:u`, JSON.stringify({ thread: "b", at: 5, message: message("u", "Originalets meddelande") }));
  const before = JSON.stringify(localStorage);
  const { d, e, box } = await open();
  expect([d.drafts.a, box, e.found, JSON.stringify(localStorage)]).toEqual([undefined, {}, {}, before]);
});

test("a picture that is gone is told, and the draft is not taken for whole", async () => {
  localStorage.setItem(`thread-draft:${LOST}:a`, JSON.stringify({ text: "Med bild", images: [{ media: "image/png", data: { picture: "0f" } }], pending: [] }));
  const { d, e } = await open(true);
  expect([d.drafts.a, e.found.a]).toMatchObject([undefined, [{ text: "Med bild", missing: true }]]);
  expect(Object.keys(localStorage).some(k => k.includes(LOST))).toBe(true);
});
