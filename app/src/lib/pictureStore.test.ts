import { beforeEach, expect, test, vi } from "vitest";

class Store {
  [key: string]: unknown;
  getItem(k: string) { return Object.hasOwn(this, k) ? String(this[k]) : null; }
  setItem(k: string, v: string) {
    if (full && this === local) throw new DOMException("full", "QuotaExceededError");
    this[k] = v;
  }
  removeItem(k: string) { delete this[k]; }
}
let full = false;
let local: Store, session: Store;
const prefix = "thread-draft:scope:";
const picture = "a".repeat(64);
const pins = () => Object.keys(local).filter(k => k.startsWith(prefix + "picture-pin:"));
const legacy = prefix + "picture-pin:6f1c0f0e-0000-4000-8000-000000000000";

beforeEach(() => {
  vi.resetModules();
  full = false;
  vi.stubGlobal("localStorage", local = new Store());
  vi.stubGlobal("sessionStorage", session = new Store());
  vi.stubGlobal("navigator", { locks: {} });
  session.setItem(prefix + "copy:a", JSON.stringify({ text: "mine", images: [{ media: "image/gif", data: { picture } }] }));
});

async function start() {
  const store = await import("./pictureStore");
  await store.openPictures("scope");
  return store;
}

test("an older tab can release its pin without taking the picture from this one", async () => {
  local.setItem(legacy, JSON.stringify([picture]));
  const { protect } = await start();
  local.removeItem(legacy);
  const [own, ...more] = pins();
  expect(more).toEqual([]);
  expect(JSON.parse(local.getItem(own)!)).toEqual([picture]);
  // Neither edits nor another start add a second one.
  expect(protect(session.getItem(prefix + "copy:a")!)).toBe(true);
  vi.resetModules();
  await start();
  expect(pins()).toEqual([own]);
});

test("a picture is not called protected until its pin is in storage", async () => {
  full = true;
  const { protect } = await start();
  const raw = session.getItem(prefix + "copy:a")!;
  expect(protect(raw)).toBe(false);
  expect(protect(JSON.stringify({ text: "no pictures", images: [] }))).toBe(true);
  full = false;
  expect(protect(raw)).toBe(true);
  expect(pins()).toHaveLength(1);
  // Something else removed it. The next check puts it back.
  local.removeItem(pins()[0]);
  expect(protect(raw)).toBe(true);
  expect(pins()).toHaveLength(1);
});
