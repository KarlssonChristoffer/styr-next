import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { duringTest } from "./test-window";
import { progress } from "./answers";
import type { AskItem, Thread } from "./types";

// Two or three windows answer the same questions, some looking at an old picture of the answers, over a line that breaks.
const names = ["one", "two", "three"];
let server: AskItem;
let random: (n: number) => number;

function store() {
  const values: Record<string, string> = {};
  return Object.assign(values, {
    setItem(name: string, value: string) { values[name] = value; },
    removeItem(name: string) { delete values[name]; },
    getItem(name: string) { return values[name] ?? null; },
  });
}
/** Real turns, unlike in the other tests: here the order is what matters. */
function locks() {
  const lines = new Map<string, Promise<unknown>>();
  return { request(name: string, run: () => unknown) {
    const turn = (lines.get(name) ?? Promise.resolve()).then(run);
    lines.set(name, turn.catch(() => {}));
    return turn;
  } };
}
const pause = (n = 0) => new Promise(done => setTimeout(done, n));
const reply = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });

beforeEach(() => {
  vi.stubGlobal("localStorage", store());
  vi.stubGlobal("sessionStorage", store());
  vi.stubGlobal("window", globalThis);
  vi.stubGlobal("navigator", { locks: locks() });
  vi.stubGlobal("fetch", async (url: string, { body }: { body?: string }) => {
    await pause(random(3));
    if (!url.endsWith("/v1/answer")) return reply({ rev: 1, items: [structuredClone(server)] });
    const line = random(4);
    if (line === 0) throw new Error("The line broke on the way there");
    if (server.status !== "open") return reply({ error: "This question is closed." }, 400);
    server = { ...server, status: "answered", answer: { choice: "allow", message: null, answers: JSON.parse(body!).answers } };
    if (line === 1) throw new Error("The line broke on the way back");
    return reply({});
  });
});
afterEach(() => vi.unstubAllGlobals());

async function open() {
  vi.resetModules();
  const d = await duringTest(import("./drafts.svelte"));
  const { styr } = await duringTest(import("./styr.svelte"));
  await duringTest(d.openDrafts("test-server"));
  styr.link = "on";
  styr.decisionIds = true;
  styr.threads = { a: { id: "a", state: "needs_you" } as Thread };
  const read = async () => {
    delete styr.talks.a;
    styr.open("a");
    await vi.waitFor(() => expect(styr.talks.a).toBeDefined());
    await pause(5);
  };
  await read();
  const w = { d, styr, read, seen: 0, view: progress(server), look() {
    // What a storage event does. Until then the window only knows of its own answers.
    d.draftChanged("a");
    w.draw();
  }, draw() {
    w.seen = d.changesTo("a");
    w.view = progress(server, d.answersTo("a", "r"));
    if (w.view.sent) void styr.confirm("a", "r", w.view.sent);
  } };
  w.look();
  return w;
}

// 841 and 1297 found faults that others missed. Raise the length to look for more.
test.each([841, 1297, ...Array.from({ length: 18 }, (_, n) => n + 1)])("what is sent is what was chosen last, and no words are lost or shown as unsent, sequence %i", async seed => {
  let state = seed * 104729;
  random = n => (state = (state * 48271) % 2147483647, Math.floor((state / 2147483647) * n));
  random(1);
  server = { id: 1, ts: 1, kind: "ask", request: "r", what: "question", status: "open", answer: null, input: { questions: names.map(question => ({ question, options: [] })) } } as unknown as AskItem;
  const windows = await Promise.all([open()]);
  for (let n = 1 + random(2); n; n--) windows.push(await open());
  const chosen: Record<string, string> = {}, said: string[] = [], log: string[] = [];
  for (let n = 0; server.status === "open"; n++) {
    expect(n, log.join()).toBeLessThan(200);
    const at = random(windows.length), w = windows[at], act = random(8);
    // Often another window has not drawn the latest answers yet.
    if (act < 4) w.look();
    if (act === 0) {
      await pause(10);
      windows[at] = await open();
      log.push(at + " reloads");
      continue;
    }
    if (w.view.sent) {
      await pause(3);
      w.look();
      continue;
    }
    const question = names[w.view.at];
    if (act === 1 && Object.keys(w.view.given).length && !w.d.answersTo("a", "r")?.sent) {
      const [back] = Object.keys(w.view.given);
      await w.d.returnAnswer("a", "r", back);
      log.push(`${at} takes back ${back}`);
      w.look();
      continue;
    }
    // Words in the box are the answer, as long as no other window has changed the draft.
    const text = w.d.drafts.a || (act % 2 ? `words ${n}` : "");
    let taken: false | Promise<boolean> | undefined;
    if (text && !w.d.draftChanged("a")) {
      if (!said.includes(text)) said.push(text);
      await w.d.keep("a", text);
      const claimed = await w.d.claimDraft("a", { text, images: [] }, () => true, () => !!(taken = w.styr.reply("a", server, text, true, w.seen)));
      if (!claimed) taken = false;
      if (taken) chosen[question] = text;
    } else if (!text) {
      // Noted at once, as the answer can be sent before this window hears. A refusal can wait for another window's answer.
      const before = chosen[question];
      chosen[question] = "Yes " + n;
      taken = w.styr.reply("a", server, "Yes " + n, false, w.seen);
      const mine = chosen[question];
      const known = Promise.resolve(taken).then(ok => { if (!ok && chosen[question] === mine) chosen[question] = before; });
      await Promise.race([known, pause(2)]);
    }
    log.push(`${at} ${text || "Yes " + n} to ${question}${taken ? "" : " refused"}`);
    w.draw();
  }
  await pause(20);
  for (const w of windows) await w.read();
  await pause(20);
  const answers = server.answer!.answers!;
  expect(answers, log.join()).toEqual(chosen);
  const last = await open();
  const left = last.d.drafts.a ?? "";
  const boxes = windows.map(w => w.d.drafts.a ?? "");
  // Words that came back can have been sent again together, as one text.
  const sent = Object.values(answers).join("\n").split("\n");
  for (const words of said.flatMap(text => text.split("\n"))) {
    if (sent.includes(words)) expect(left.split("\n"), `sent, but shown as unsent: ${words}; ${log}`).not.toContain(words);
    else expect([left, ...boxes].join("\n").split("\n"), `lost: ${words}; ${log}`).toContain(words);
  }
  expect(last.d.answersTo("a", "r")).toBeUndefined();
}, 20_000);

test("two questions with the same words are answered one at a time, one in each window", async () => {
  random = n => n - 1;
  server = { id: 1, ts: 1, kind: "ask", request: "r", what: "question", status: "open", answer: null, input: { questions: [{ question: "same" }, { question: "same" }] } } as unknown as AskItem;
  const [a, b] = [await open(), await open()];
  await a.styr.reply("a", server, "first", false, a.seen);
  b.look();
  expect(b.view.at).toBe(1);
  await b.d.keep("a", "second");
  await b.d.claimDraft("a", { text: "second", images: [] }, () => true, () => !!b.styr.reply("a", server, "second", true, b.seen));
  await vi.waitFor(() => expect(server.status).toBe("answered"));
  expect(server.answer!.answers).toEqual({ same: "Question 1: first\nQuestion 2: second" });
  await pause(20);
  await b.read();
  await pause(20);
  expect((await open()).d.drafts.a ?? "").toBe("");
});
