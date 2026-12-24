import { afterEach, expect, test, vi } from "vitest";
import { styr } from "./styr.svelte";

afterEach(() => vi.unstubAllGlobals());

const answer = (ok: boolean, body: object = {}) => vi.fn(async () => ({ ok, status: ok ? 200 : 400, json: async () => body }));

test("the first message in a thread shows at once and is sent", async () => {
  const fetch = answer(true);
  vi.stubGlobal("fetch", fetch);
  styr.send("a", "hej", []);
  expect(styr.outbox.a.map((o) => o.text)).toEqual(["hej"]);
  await vi.waitFor(() => expect(fetch).toHaveBeenCalledOnce());
});

test("a message that did not get through stays, says why, and can be sent again as the same message", async () => {
  vi.stubGlobal("fetch", answer(false, { error: "trasigt" }));
  styr.send("b", "hej", []);
  await vi.waitFor(() => expect(styr.outbox.b[0].error).toBe("trasigt"));
  const again = answer(true);
  vi.stubGlobal("fetch", again);
  await styr.deliver("b", styr.outbox.b[0].uuid);
  expect(styr.outbox.b[0].error).toBeNull();
  const sent = JSON.parse((again.mock.calls[0] as unknown as [string, { body: string }])[1].body);
  expect(sent.uuid).toBe(styr.outbox.b[0].uuid);
});

test("every kind of news about a thread is taken in", async () => {
  const text = (id: number) => ({ id, ts: 0, kind: "note", text: "x" }) as const;
  vi.stubGlobal("fetch", answer(true, { threads: [], folders: [], limit: null, claude: true, rev: 0, items: [] }));
  await styr.load();
  styr.talks.c = { rev: 1, items: [text(1), text(2)] };
  styr.hear({ t: "drop", thread: "c", rev: 2, id: 1 });
  expect(styr.talks.c).toEqual({ rev: 2, items: [text(2)] });
});
