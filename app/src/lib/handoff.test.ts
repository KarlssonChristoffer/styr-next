import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import type { Picture } from "./styr.svelte";

// Closing the window right after Enter can keep the outbox record but lose the removal of the draft it came from.
vi.mock("./native", () => ({ server: async () => ({ port: 1, token: "test-server" }), notify: async () => {} }));

const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode("test-server"));
const scope = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
const draftKey = `thread-draft:${scope}:a`;
const uuid = "11111111-1111-4111-8111-111111111111";
const outKey = `server-outgoing:${scope}:${uuid}`;
const images: Picture[] = [{ media: "image/gif", data: "Yg==" }];
const other: Picture[] = [{ media: "image/gif", data: "Yw==" }];
const said = { uuid, text: "shared", images, error: null };

function store() {
  const values: Record<string, string> = {};
  return Object.assign(values, {
    setItem(key: string, value: string) { values[key] = value; },
    removeItem(key: string) { delete values[key]; },
    getItem(key: string) { return values[key] ?? null; },
  });
}
/** The body of every message the window tried to send. No answer comes. */
let posts: { uuid: string; text: string; images: Picture[] }[];
/** What waits for a lock another window holds. Null when no other window does. */
let queue: (() => void)[] | null;
const release = () => queue!.splice(0).forEach(go => go());

beforeEach(() => {
  vi.resetModules();
  posts = [];
  queue = null;
  vi.stubGlobal("localStorage", store());
  vi.stubGlobal("sessionStorage", store());
  vi.stubGlobal("window", { setTimeout: () => 0 });
  vi.stubGlobal("WebSocket", class {});
  vi.stubGlobal("navigator", { locks: { request: async (_: string, commit: () => unknown) => {
    if (queue) await new Promise<void>(go => queue!.push(go));
    return commit();
  } } });
  vi.stubGlobal("fetch", vi.fn((_: string, init: { body: string }) => {
    posts.push(JSON.parse(init.body));
    return new Promise(() => {});
  }));
});
afterEach(() => vi.unstubAllGlobals());

const seed = (draft: object = {}) => {
  localStorage.setItem(draftKey, JSON.stringify({ text: "shared", images, pending: [], revision: uuid, ...draft }));
  localStorage.setItem(outKey, JSON.stringify({ thread: "a", message: said, at: 1 }));
};
async function start() {
  const d = await duringTest(import("./drafts.svelte"));
  const { styr } = await duringTest(import("./styr.svelte"));
  const composer = { text: "", images: [] as Picture[] };
  await duringTest(styr.start());
  Object.assign(composer, { text: d.drafts.a ?? "", images: d.pictures.a ?? [] });
  d.receiveDraft("a", (text, images) => Object.assign(composer, { text, images }));
  const enter = () => {
    const { text, images } = composer;
    return d.claimDraft("a", { text, images }, () => true, id => styr.send("a", text.trim(), images, id));
  };
  return { d, styr, composer, enter };
}
/** Everything that does not wait for a lock or an answer has happened. */
const settle = () => new Promise(done => setTimeout(done, 5));
const ids = (out: { uuid: string }[]) => out.map(o => o.uuid);

test("a draft whose message is already in the outbox is not offered a second time", async () => {
  seed({ text: "shared\n" });
  const { d, styr, composer } = await start();
  await vi.waitFor(() => expect(localStorage.getItem(draftKey)).toBeNull());
  expect(d.drafts.a).toBeUndefined();
  expect(composer).toEqual({ text: "", images: [] });
  expect(styr.outbox.a).toMatchObject([{ uuid, text: "shared", images }]);
  expect(localStorage.getItem(outKey)).not.toBeNull();
  expect(posts).toEqual([]);
});

test("sending the leftover draft before it is cleared retries the one message", async () => {
  seed();
  queue = [];
  const { d, styr, enter } = await start();
  // The first lock belongs to the cleanup. Drop it, as when the browser refuses it.
  queue = null;
  expect(await enter()).toBe(true);
  expect(ids(styr.outbox.a)).toEqual([uuid]);
  expect(posts).toEqual([{ uuid, text: "shared", images }]);
  expect(d.drafts.a).toBeUndefined();
  expect(JSON.parse(localStorage.getItem(outKey)!).at).toBe(1);
});

test("a message already on its way is not posted again", async () => {
  const { styr } = await start();
  expect(styr.send("a", "shared", images, uuid)).toBe(true);
  expect(styr.send("a", "shared", images, uuid)).toBe(true);
  expect(ids(styr.outbox.a)).toEqual([uuid]);
  expect(posts).toHaveLength(1);
});

test.each([["text", "newer", images], ["picture", "shared", other]] as const)("a different %s never borrows an ID from the outbox", async (_, text, pictures) => {
  const { styr } = await start();
  styr.send("a", "shared", images, uuid);
  expect(styr.send("a", text, [...pictures], uuid)).toBe(true);
  expect(styr.outbox.a).toMatchObject([{ uuid, text: "shared", images }, { text, images: pictures }]);
  expect(new Set(ids(styr.outbox.a)).size).toBe(2);
  expect(new Set(ids(posts)).size).toBe(2);
});

test("a retry saves the message again when another window has removed its record, or keeps the draft", async () => {
  seed();
  queue = [];
  const { d, enter, styr } = await start();
  queue = null;
  localStorage.removeItem(outKey);
  const { setItem } = localStorage;
  localStorage.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };
  expect(await enter()).toBe(false);
  expect(d.drafts.a).toBe("shared");
  expect(posts).toEqual([]);
  localStorage.setItem = setItem;
  expect(await enter()).toBe(true);
  expect(localStorage.getItem(outKey)).not.toBeNull();
  expect(ids(styr.outbox.a)).toEqual([uuid]);
});

test("a newer saved draft stays, and is sent as its own message", async () => {
  const revision = "22222222-2222-4222-8222-222222222222";
  seed({ text: "shared and more", revision });
  const { d, styr, enter } = await start();
  await settle();
  expect(d.drafts.a).toBe("shared and more");
  expect(JSON.parse(localStorage.getItem(draftKey)!).revision).toBe(revision);
  expect(await enter()).toBe(true);
  expect(ids(styr.outbox.a)).toEqual([uuid, revision]);
});

test("an edit recovered from this tab stays", async () => {
  seed();
  sessionStorage.setItem(draftKey, JSON.stringify({ revision: uuid, text: "shared, edited", images: [0] }));
  const { d } = await start();
  await settle();
  expect(d.drafts.a).toBe("shared, edited");
  expect(d.pictures.a).toEqual(images);
  expect(JSON.parse(localStorage.getItem(draftKey)!).text).toBe("shared, edited");
});

test("an edit made while another window holds the draft stays, and the window opens meanwhile", async () => {
  seed();
  queue = [];
  const { d, styr } = await start();
  const saved = d.keep("a", "shared and typed", images);
  release();
  expect(await saved).toBe(true);
  await settle();
  expect(d.drafts.a).toBe("shared and typed");
  const { text, revision } = JSON.parse(localStorage.getItem(draftKey)!);
  expect(text).toBe("shared and typed");
  expect(revision).not.toBe(uuid);
  expect(ids(styr.outbox.a)).toEqual([uuid]);
});

test("a lost picture edit and a message being taken back keep what they need", async () => {
  const pending = [{ uuid: "b", text: "B", images: other }];
  seed({ pending });
  const { d } = await start();
  await vi.waitFor(() => expect(JSON.parse(localStorage.getItem(draftKey)!).text).toBe(""));
  expect(JSON.parse(localStorage.getItem(draftKey)!).pending).toEqual(pending);
  expect(d.hasWithdrawals("a", "b")).toBe(true);

  vi.resetModules();
  seed();
  sessionStorage.setItem(draftKey, JSON.stringify({ revision: uuid, text: "shared with a new picture", incomplete: true }));
  const again = await start();
  await settle();
  expect(again.d.incomplete.a).toBe("shared with a new picture");
  expect(again.d.drafts.a).toBe("shared");
});

test("a newline typed before the cleanup lock is granted is a new edit", async () => {
  seed();
  queue = [];
  const { d } = await start();
  const saved = d.keep("a", "shared\n", images);
  release();
  expect(await saved).toBe(true);
  await settle();
  expect(d.drafts.a).toBe("shared\n");
  expect(JSON.parse(localStorage.getItem(draftKey)!).revision).not.toBe(uuid);
  expect(posts).toEqual([]);
});
