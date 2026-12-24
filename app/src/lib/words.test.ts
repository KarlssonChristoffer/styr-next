import { expect, test } from "vitest";
import type { AskItem, Item, Thread, ToolItem } from "./types";
import * as words from "./words";
import { doing, inCopy, leftRunning, outcome, project, answered, byNeed, inside, leave, limit, plain, rule, status, shelf, sum, took, tool, unmarked, when } from "./words";

const ran = (name: string, input: object) => ({ kind: "tool", name, input, status: "ok" }) as unknown as ToolItem;

test("several tools become one sentence", () => {
  const all = [ran("Read", { file_path: "C:\\a\\x.ts" }), ran("Read", { file_path: "/a/y.ts" }), ran("Edit", { file_path: "/a/x.ts" }), ran("Bash", { command: "npm test" })];
  expect(sum(all)).toBe("Edited x.ts and ran a command");
  const tested = { ...ran("Bash", { command: "npm test" }), status: "ok", output: "...\n12 tester gick igenom\n" } as ToolItem;
  expect(sum([...all, tested])).toBe("Edited x.ts");
  expect(outcome([...all, tested])).toBe("12 tester gick igenom");
  expect(sum([ran("Read", { file_path: "a/x.ts" }), ran("Read", { file_path: "a/x.ts" })])).toBe("Read x.ts");
});

const use = (id: string, status: ToolItem["status"], name = "Bash", input: object = { command: "npm test" }) =>
  ({ ...ran(name, input), tool_id: id, status, output: "", ts: 1000, ended: status === "running" ? null : 9000 }) as ToolItem;

test.each(["running", "stopped"] as const)("shared tool outcomes stay unknown while internally %s", status => {
  const pair = [0, 1].map(id => ({ ...use(String(id), status), id, outcome_unknown: true }));
  expect(words.tally(pair, new Map())).toMatchObject({ running: 0, stopped: 0, unknown: 2 });
  expect(pair.map(t => words.verb(t))).toEqual(["Run", "Run"]);
  expect(words.lasted(pair[0], [])).toBe("");
  expect(words.silent(pair[0])).toBe("Outcome unknown");
});

test.each(["running", "stopped"] as const)("a group keeps decisions made before an overlap while internally %s", status => {
  const row = (id: number) => ({ ...use("t" + id, status), id, outcome_unknown: true });
  const ask = (id: number, about: number, state: AskItem["status"], choice?: string) =>
    ({ id, ts: 2000, kind: "ask", what: "permission", tool: "Bash", tool_id: "t" + about, input: { command: "npm test" }, status: state, answer: choice ? { choice } : null }) as AskItem;
  const count = (...items: Item[]) => words.tally(items.filter((i) => i.kind === "tool"), words.decisions(items).beside);
  const none = { allowed: 0, denied: 0, waiting: 0, failed: 0, stopped: 0, running: 0, unfinished: 0, unknown: 2 };
  // The question came first, then a second use of the same engine ID.
  expect(count(row(1), ask(2, 1, "denied", "deny"), row(3))).toEqual({ ...none, denied: 1 });
  expect(count(row(1), ask(2, 1, "open"), row(3))).toEqual({ ...none, waiting: 1 });
  expect(count(row(1), ask(2, 1, "allowed", "allow"), row(3))).toEqual({ ...none, allowed: 1 });
  // A stop or a lost answer is no decision.
  expect(count(row(1), ask(2, 1, "denied"), row(3))).toEqual(none);
  expect(count(row(1), ask(2, 1, "gone", "deny"), row(3))).toEqual(none);
  // Other steps in the group still count once each.
  const others = [{ ...use("t4", "running"), id: 4 }, { ...use("t5", "failed"), id: 5 }];
  expect(count(row(1), ask(2, 1, "denied", "deny"), row(3), ...others)).toEqual({ ...none, denied: 1, running: 1, failed: 1 });
});

test("a group claims only what finished", () => {
  const edit = (id: string, status: ToolItem["status"]) => use(id, status, "Edit", { file_path: "/a/" + id + ".ts" });
  expect(sum([edit("one", "ok"), edit("two", "failed"), use("b", "stopped"), use("c", "running")])).toBe("Edited one.ts");
  expect(sum([use("a", "ok"), use("b", "failed"), use("c", "stopped")])).toBe("Ran a command");
  // Nothing finished, so there is nothing to claim. The counts beside it say what happened.
  expect(sum([edit("one", "failed"), use("b", "stopped"), use("c", "running")])).toBe("3 steps");
  // Reading is worth telling when the edit after it never happened.
  expect(sum([use("r", "ok", "Read", { file_path: "/a/r.ts" }), edit("one", "failed")])).toBe("Read r.ts");
});

test("a group counts each unfinished step once", () => {
  const all = [use("a", "ok"), use("b", "failed"), use("c", "failed"), use("d", "stopped"), use("e", "running"), use("f", "running"), use("g", "running")];
  all.forEach((t, i) => (t.id = i));
  const leave = new Map([[0, "you allowed"], [2, "you denied"], [5, "waiting for you"], [6, "you denied"]]);
  expect(words.tally(all, leave)).toEqual({ allowed: 1, denied: 2, waiting: 1, failed: 1, stopped: 1, running: 1, unfinished: 0, unknown: 0 });
});

test("a tool line says it happened only when it did", () => {
  const verb = (status: ToolItem["status"], leave?: string, name?: string) => words.verb(use("a", status, name), leave);
  expect(verb("ok")).toBe("Ran");
  expect(verb("ok", "you allowed")).toBe("Ran");
  expect(verb("running")).toBe("Running");
  expect(verb("running", "you allowed")).toBe("Running");
  for (const [status, leave] of [["running", "waiting for you"], ["running", "you denied"], ["failed", "you denied"], ["stopped", "you denied"], ["stopped", ""], ["stopped", "you allowed"], ["failed", ""]] as const) {
    expect(verb(status, leave)).toBe("Run");
    expect(verb(status, leave, "Edit")).toBe("Edit");
    expect(verb(status, leave, "Write")).toBe("Write");
  }
  // The agent's own description needs no verb.
  expect(words.verb(use("a", "stopped", "Bash", { command: "npm test", description: "Kör testerna" }))).toBe("");
});

test("an opened line without output does not call an unfinished tool done", () => {
  expect(words.silent(use("a", "ok"))).toBe("Done. No output.");
  expect(words.silent(use("a", "failed"))).toBe("Failed. No output.");
  expect(words.silent(use("a", "stopped"))).toBe("Stopped before completion");
  expect(words.silent(use("a", "stopped"), "you denied")).toBe("Not run");
  expect(words.silent(use("a", "failed"), "you denied")).toBe("Not run");
  expect(words.silent(use("a", "running"))).toBe("");
});

test("time that can include waiting for the user is not shown as the tool's", () => {
  const ask = (ts: number, tool_id: string | null) => ({ ...request("permission", "gone"), ts, tool_id });
  const tool = use("a", "stopped");
  const time = (...others: (AskItem | ToolItem)[]) => words.lasted(tool, words.waits([tool, ...others]));
  expect(time()).toBe("8 s");
  expect(time(ask(1000, "a"))).toBe("");
  // Another tool's question can hold this one up, as can one from inside a subagent.
  expect(time(ask(5000, "b"))).toBe("");
  expect(time(ask(5000, null))).toBe("");
  // The question came first, and its tool was still open when this one was sent.
  expect(time(ask(500, "b"), { ...use("b", "ok"), ts: 400, ended: 7000 })).toBe("");
  expect(time(ask(500, "b"), { ...use("b", "ok"), ts: 400, ended: 900 })).toBe("8 s");
  expect(time(ask(9500, "b"))).toBe("8 s");
  expect(words.lasted({ ...tool, ended: 4000 }, [])).toBe("");
  expect(words.lasted({ ...tool, ended: null }, [])).toBe("");
});

test("a tool nobody taught it about still gets a line", () => {
  expect(tool("mcp__google_drive__read_file", {}).what).toBe("read file (google drive)");
  expect(tool("Nytt").what).toBe("Nytt");
  expect(tool("Bash", undefined).what).toBe("");
  expect(tool("Bash", { command: 'cd "C:/a b/c" && npm test' }).what).toBe("npm test");
  expect(tool("Bash", { command: "npm test", description: "Kör testerna" }).what).toBe("Kör testerna");
  expect(tool("Bash", { description: "Kör testerna" })).not.toHaveProperty("did");
});

test("the list knows whose turn it is", () => {
  const t = (over: Partial<Thread>) => shelf({ state: "idle", unread: false, archived: false, ...over } as Thread);
  expect(t({ state: "needs_you" })).toBe("you");
  expect(t({ unread: true })).toBe("you");
  expect(t({ state: "working", unread: true })).toBe("working");
  expect(t({})).toBe("rest");
  expect(t({ archived: true, unread: true })).toBe("done");
});

test("rules are told in words", () => {
  expect(rule([{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: "git push:*" }] }])).toBe("all commands starting with git push");
  const one = (toolName: string, ruleContent: string) => rule([{ type: "addRules", rules: [{ toolName, ruleContent }] }]);
  expect(one("Read", "//c/Users/x/**")).toBe("read c:/Users/x/**");
  expect(one("WebFetch", "domain:svt.se")).toBe("read pages on svt.se");
});

function request(what: AskItem["what"], status: AskItem["status"], answer: AskItem["answer"] = null): AskItem {
  return { id: 1, ts: 0, kind: "ask", request: "one", tool_id: null, what, status, answer, reason: null, rules: [],
    tool: what === "permission" ? "Bash" : what === "plan" ? "ExitPlanMode" : "AskUserQuestion", input: { command: "ls" } };
}

const deny = { choice: "deny", message: null, answers: null };
const allow = { ...deny, choice: "allow" };
const reply = { ...deny, message: "Nej, behåll ÅÄÖ!" };

test.each(["permission", "question", "plan"] as const)("%s closed without a saved answer says neither who nor why", what => {
  const subject = what === "permission" ? " about ls" : "";
  // The agent may have ended while it waited, or while an answer was on its way.
  expect(answered(request(what, "gone"))).toBe("Closed without a confirmed answer" + subject);
  // A stop takes back an answer that has not arrived, so the user may have chosen something.
  expect(answered(request(what, "denied"))).toBe("Stopped without a confirmed answer" + subject);
  for (const status of ["gone", "denied"] as const) {
    expect(answered(request(what, status), true)).not.toMatch(/\byou\b|\bagent\b/i);
  }
});

test.each(["permission", "question", "plan"] as const)("%s distinguishes expiry from unconfirmed delivery", what => {
  expect(answered(request(what, "gone"))).not.toContain("Delivery");
  const attempted = what === "question" ? { ...allow, answers: { Colour: "Blå" } } : allow;
  for (const answer of [attempted, deny]) {
    expect(answered(request(what, "gone", answer))).toContain("Delivery of your answer could not be confirmed.");
  }
});

test("a stopped question, a refusal and a written reply have distinct histories", () => {
  expect(answered(request("question", "denied"))).toBe("Stopped without a confirmed answer");
  expect(answered(request("question", "denied", deny))).toBe("You declined to answer");
  expect(answered(request("question", "denied", reply))).toBe("You replied: Nej, behåll ÅÄÖ!");
  // Answered.svelte already prints each individual answer.
  expect(answered(request("question", "answered", { ...allow, answers: { Colour: "Blå" } }))).toBe("");
});

test("plan history distinguishes Stop, rejection, changes and approval", () => {
  expect(answered(request("plan", "denied"))).toBe("Stopped without a confirmed answer");
  expect(answered(request("plan", "denied", deny))).toBe("You rejected the plan");
  expect(answered(request("plan", "denied", reply))).toBe("You requested changes: Nej, behåll ÅÄÖ!");
  expect(answered(request("plan", "allowed", allow))).toBe("You approved the plan");
});

test("the tool row never assigns a decision to an expired or stopped request", () => {
  const thread = { ...allow, choice: "allow_thread" };
  for (const answer of [null, deny, allow, thread]) expect(leave(request("permission", "gone", answer))).toBe("");
  expect(leave(request("permission", "denied"))).toBe("");
  expect(leave(request("permission", "denied", deny))).toBe("you denied");
  expect(leave(request("permission", "allowed", allow))).toBe("you allowed");
  expect(leave(request("permission", "allowed", thread))).toBe("you allowed in this thread");
  expect(leave(request("permission", "open"))).toBe("waiting for you");
});

/** Items in the order given. Each tool with the same ID is a use of its own. */
function told(...items: (Partial<ToolItem> | Partial<AskItem>)[]) {
  const all = items.map((i, id) => ({ ...i, id })) as Item[];
  const { beside, told } = words.decisions(all);
  return {
    rows: all.filter((i) => i.kind === "tool").map((t) => beside.get(t.id) ?? ""),
    alone: all.filter((i): i is AskItem => i.kind === "ask" && !told.has(i.id)).map((a) => answered(a, true)),
  };
}
const step = (ts: number, status: ToolItem["status"], over: Partial<ToolItem> = {}) => ({ ...use("same", status, "Bash", { command: "ls" }), ts, ended: status === "running" ? null : ts + 100, ...over });
const asked = (ts: number, status: AskItem["status"], answer: AskItem["answer"] = null, over: Partial<AskItem> = {}) => ({ ...request("permission", status, answer), ts, tool_id: "same", ...over });

test("one tool and its question belong together", () => {
  expect(told(step(0, "failed"), asked(50, "denied", deny))).toEqual({ rows: ["you denied"], alone: [] });
  expect(told(step(0, "running"), asked(50, "open"))).toEqual({ rows: ["waiting for you"], alone: [] });
  expect(told(step(0, "stopped"), asked(50, "denied"))).toEqual({ rows: [""], alone: [] });
  // Only one tool has the ID, so the question can also have been heard of first.
  expect(told(asked(50, "allowed", allow), step(60, "ok"))).toEqual({ rows: ["you allowed"], alone: [] });
  expect(told(step(0, "ok"), asked(50, "allowed", allow, { tool_id: "other" }))).toEqual({ rows: [""], alone: ["You allowed ls"] });
});

test("a reused tool ID keeps a decision with the use it was about", () => {
  const no = asked(50, "denied", deny);
  expect(told(step(0, "failed"), no, step(200, "ok"))).toEqual({ rows: ["you denied", ""], alone: [] });
  expect(told(step(0, "failed"), no, step(200, "running"))).toEqual({ rows: ["you denied", ""], alone: [] });
  expect(told(step(0, "failed"), no, step(200, "ok"), asked(250, "allowed", allow))).toEqual({ rows: ["you denied", "you allowed"], alone: [] });
  expect(told(step(0, "ok"), step(200, "failed"), asked(250, "denied", deny))).toEqual({ rows: ["", "you denied"], alone: [] });
  expect(told(step(0, "failed"), no, step(200, "running"), asked(250, "open"))).toEqual({ rows: ["you denied", "waiting for you"], alone: [] });
});

test("a decision that could be about several uses is told by itself", () => {
  const no = asked(150, "denied", deny), yes = asked(150, "allowed", allow);
  const alone = ["You denied ls"];
  // Before every use, and after one had ended.
  expect(told(no, step(200, "failed"), step(400, "failed"))).toEqual({ rows: ["", ""], alone });
  expect(told(step(0, "failed"), no, step(200, "failed"))).toEqual({ rows: ["", ""], alone });
  expect(told(step(0, "ok"), step(200, "ok"), asked(900, "allowed", allow))).toEqual({ rows: ["", ""], alone: ["You allowed ls"] });
  expect(told(step(0, "ok"), yes)).toEqual({ rows: [""], alone: ["You allowed ls"] });
  expect(told(step(0, "failed"), { ...no, ts: 100 }, step(100, "failed"))).toEqual({ rows: ["", ""], alone });
  // Nothing says when the first ended.
  expect(told(step(0, "failed", { ended: null }), no, step(200, "failed"))).toEqual({ rows: ["", ""], alone });
  // What was denied did not succeed, and a question about another tool is not about this one.
  expect(told(no, step(200, "ok"))).toEqual({ rows: [""], alone });
  expect(told(step(100, "failed"), { ...no, tool: "Edit", input: { file_path: "/a/x.ts" } })).toEqual({ rows: [""], alone: ["You denied x.ts"] });
});

test("an overlapping command omitted by the server keeps its own denial out of the group", () => {
  const no = asked(30, "denied", deny, { input: { command: "beta" } });
  const first = step(0, "failed", { input: { command: "alpha" } });
  const later = step(200, "ok");
  const alone = ["You denied beta"];
  expect(told(first, no)).toEqual({ rows: [""], alone });
  expect(told(first, no, later)).toEqual({ rows: ["", ""], alone });
  const all = [first, no, later].map((i, id) => ({ ...i, id })) as Item[];
  const tools = all.filter((i): i is ToolItem => i.kind === "tool");
  expect(words.tally(tools, words.decisions(all).beside)).toMatchObject({ allowed: 0, denied: 0, failed: 1 });
});

test("a question about the next command cannot approve a still running earlier command", () => {
  const input = { command: "two" };
  const yes = asked(30, "allowed", allow, { input });
  const first = step(0, "ok", { input: { command: "one" } });
  const second = step(200, "ok", { input });
  expect(told(first, yes, second)).toEqual({ rows: ["", ""], alone: ["You allowed two"] });
  expect(told(first, yes, second, { ...yes, ts: 220 })).toEqual({ rows: ["", "you allowed"], alone: ["You allowed two"] });
});

test("overlapping identical uses leave a shared decision separate", () => {
  expect(told(step(0, "failed"), step(10, "failed"), asked(30, "denied", deny)))
    .toEqual({ rows: ["", ""], alone: ["You denied ls"] });
});

/** Clips a tool row's text as `clip_str` in `server/src/model.rs` does. The question keeps all of it. */
function clipped(text: string, max = 20_000) {
  const bytes = new TextEncoder().encode(text);
  if (bytes.length <= max) return text;
  let end = max;
  while ((bytes[end] & 0xc0) === 0x80) end--;
  const kept = new TextDecoder().decode(bytes.slice(0, end));
  return `${kept}\n… (${[...text.slice(kept.length)].length} more characters)`;
}
const write = (content: string) => ({ file_path: "/a/big.txt", content });
/** A tool and a question with the same ID, each with its own whole input, and what the row then says. */
function pending(name: string, whole: object, about: object, status: AskItem["status"] = "open", answer: AskItem["answer"] = null) {
  const input = Object.fromEntries(Object.entries(whole).map(([k, v]) => [k, clipped(v)]));
  const row = { ...step(0, "running", { name, input }), id: 1 } as ToolItem;
  const ask = { ...asked(50, status, answer, { tool: name, input: about }), id: 2 };
  const { beside, told } = words.decisions([row, ask]);
  const said = beside.get(1) ?? "";
  return { row: `${words.verb(row, said)} · ${said}`, told: told.has(2), counts: words.tally([row], beside) };
}
const none = { allowed: 0, denied: 0, waiting: 0, failed: 0, stopped: 0, running: 0, unfinished: 0, unknown: 0 };

test.each([
  ["ASCII", "a".repeat(20_000), "a".repeat(20_001)],
  ["two-byte letters", "å".repeat(10_000), "å".repeat(10_000) + "a"],
  ["a letter across the limit", "a".repeat(19_998) + "å", "a".repeat(19_999) + "å"],
  ["an emoji across the limit", "a".repeat(19_996) + "😀", "a".repeat(19_997) + "😀"],
])("a pending tool is not told as running when its input was clipped: %s", (_, fits, over) => {
  expect([fits, over].map((t) => new TextEncoder().encode(t).length)).toEqual([20_000, 20_001]);
  for (const [name, verb, input] of [["Write", "Write", write], ["Bash", "Run", (command: string) => ({ command })]] as const) {
    expect(pending(name, input(fits), input(fits))).toEqual({ row: `${verb} · waiting for you`, told: true, counts: { ...none, waiting: 1 } });
    // Nothing proves what the question is about, so the row does not say that it waits for the user either.
    expect(pending(name, input(over), input(over))).toEqual({ row: `${verb} · not finished`, told: false, counts: { ...none, unfinished: 1 } });
  }
});

test("a shared beginning does not make a question about this tool", () => {
  const start = "a".repeat(20_000);
  for (const [name, verb, input] of [["Write", "Write", write], ["Bash", "Run", (command: string) => ({ command })]] as const) {
    // The first two look the same once clipped. The last was never clipped at all.
    for (const [whole, about] of [["x", "y"], ["x", "yy"], ["", "y"]]) {
      expect(pending(name, input(start + whole), input(start + about))).toMatchObject({ row: `${verb} · not finished`, told: false });
      expect(pending(name, input(start + whole), input(start + about), "denied", deny)).toMatchObject({ row: `${verb} · not finished`, told: false, counts: { denied: 0 } });
    }
  }
});

test("a long input stays separate from its decision, and runs once allowed", () => {
  const long = write("a".repeat(20_001));
  expect(pending("Write", long, long, "allowed", allow)).toEqual({ row: "Writing · ", told: false, counts: { ...none, running: 1 } });
  const row = step(0, "ok", { name: "Write", input: write(clipped(long.content)) });
  const about = { tool: "Write", input: long };
  expect(told(row, asked(50, "allowed", allow, about))).toEqual({ rows: [""], alone: ["You allowed big.txt"] });
  expect(told({ ...row, status: "failed" }, asked(50, "denied", reply, about))).toEqual({ rows: [""], alone: ["You denied big.txt and replied: Nej, behåll ÅÄÖ!"] });
});

test("an unclear question changes only the tools it could be about", () => {
  const beta = { input: { command: "beta" } };
  const running = step(0, "running");
  expect(told(running, asked(50, "open", null, { ...beta, tool_id: "other" })).rows).toEqual([""]);
  expect(told(running, asked(50, "open", null, { ...beta, tool_id: null })).rows).toEqual([""]);
  expect(told(running, asked(50, "open", null, { tool: "Edit", input: { file_path: "/a/x.ts" } })).rows).toEqual([""]);
  // Already allowed, so the open question is about another use.
  expect(told(running, asked(20, "allowed", allow), asked(50, "open", null, beta)).rows).toEqual(["you allowed"]);
  // A finished use is told as it ended, and a question denied before this use began was not about it.
  expect(told(step(0, "ok"), asked(50, "open", null, beta)).rows).toEqual([""]);
  expect(told(step(0, "failed"), asked(50, "denied", deny, beta), step(200, "running")).rows).toEqual(["", ""]);
  // Two alike are running and either can be the one asked about.
  expect(told(running, step(10, "running"), asked(50, "open")).rows).toEqual(["not finished", "not finished"]);
  // Closed without an answer: nothing is waited for any more.
  expect(told(running, asked(50, "gone", null, beta)).rows).toEqual([""]);
});

test("two different decisions about one row are both told, and neither is picked", () => {
  const no = asked(20, "denied", deny), yes = asked(50, "allowed", allow);
  expect(told(step(0, "failed"), no, yes)).toEqual({ rows: [""], alone: ["You denied ls", "You allowed ls"] });
  expect(told(step(0, "failed"), yes, no)).toEqual({ rows: [""], alone: ["You allowed ls", "You denied ls"] });
  expect(told(step(0, "failed"), no, no)).toEqual({ rows: ["you denied"], alone: [] });
  // What it waits for now matters most, and the earlier choice is still told.
  expect(told(step(0, "running"), no, asked(50, "open")).rows).toEqual(["waiting for you"]);
  expect(told(step(0, "running"), no, asked(50, "open")).alone).toContain("You denied ls");
  // A request that closed without a confirmed answer decides nothing.
  expect(told(step(0, "ok"), asked(20, "gone", deny), yes).rows).toEqual(["you allowed"]);
});

test("a group counts a decision once when its tool ID is reused", () => {
  const all = [step(0, "failed"), asked(50, "denied", deny), step(200, "ok")].map((i, id) => ({ ...i, id })) as Item[];
  const tools = all.filter((i): i is ToolItem => i.kind === "tool");
  expect(words.tally(tools, words.decisions(all).beside)).toEqual({ allowed: 0, denied: 1, waiting: 0, failed: 0, stopped: 0, running: 0, unfinished: 0, unknown: 0 });
});

test("a reused tool ID never shows a time that can include waiting", () => {
  const first = step(0, "failed", { ended: 9000 }), second = step(10000, "ok", { ended: 19000 });
  const spans = words.waits([first, asked(50, "denied", deny), second] as Item[]);
  expect([words.lasted(first, spans), words.lasted(second, spans)]).toEqual(["", ""]);
});

test("permission history reports only confirmed decisions", () => {
  const thread = { ...allow, choice: "allow_thread" };
  expect(answered(request("permission", "denied"))).toBe("Stopped without a confirmed answer about ls");
  expect(answered(request("permission", "denied", deny))).toBe("You denied ls");
  expect(answered(request("permission", "denied", reply))).toBe("You replied: Nej, behåll ÅÄÖ!");
  expect(answered(request("permission", "allowed", allow))).toBe("You allowed ls");
  expect(answered(request("permission", "allowed", thread))).toBe("You allowed ls for this thread");
  expect(answered(request("permission", "gone", thread))).toContain("Allow in this thread");
});

test("a written refusal names the command when no tool row does", () => {
  const no = request("permission", "denied", reply);
  expect(answered(no, true)).toBe("You denied ls and replied: Nej, behåll ÅÄÖ!");
  expect(answered({ ...no, tool: "Edit", input: { file_path: "/a/x.ts" } }, true)).toBe("You denied x.ts and replied: Nej, behåll ÅÄÖ!");
  expect(answered({ ...no, input: {} }, true)).toBe("You denied Bash and replied: Nej, behåll ÅÄÖ!");
  expect(answered(request("permission", "denied", deny), true)).toBe("You denied ls");
});

test("unconfirmed delivery preserves the attempted choice or the original words", () => {
  expect(answered(request("permission", "gone", allow))).toContain("Allow once");
  expect(answered(request("permission", "gone", deny))).toContain("Deny");
  expect(answered(request("plan", "gone", allow))).toContain("Run plan");
  expect(answered(request("plan", "gone", deny))).toContain("Reject plan");
  for (const what of ["question", "plan", "permission"] as const) {
    expect(answered(request(what, "gone", reply))).toContain(reply.message);
  }
});

test("the list says what is wanted, most urgent first", () => {
  const t = (over: Partial<Thread>) => ({ state: "idle", unread: false, archived: false, updated: 1, ...over }) as Thread;
  expect(status(t({ state: "needs_you", wants: { what: "question", tool: "AskUserQuestion", text: "Vilken färg?" } }))).toBe("Vilken färg?");
  expect(status(t({ state: "needs_you", wants: { what: "permission", tool: "Bash", text: "Skicka grenen" } }))).toBe("Skicka grenen?");
  expect(status(t({ question: "Vill du byta?" }))).toBe("Vill du byta?");
  expect(shelf(t({ question: "Vill du byta?" }))).toBe("you");
  const all = [t({ unread: true, updated: 9 }), t({ state: "failed" }), t({ state: "needs_you" })].sort(byNeed);
  expect(all.map((x) => x.state)).toEqual(["needs_you", "failed", "idle"]);
});

// The same pairs are in server/src/model.rs.
test("marks for bold and code are not shown", () => {
  for (const [raw, shown] of [
    ["says **Pay** in `cart.ts` now", "says Pay in cart.ts now"],
    ["*Pay*, **P**ay and ***Pay***", "Pay, Pay and Pay"],
    ["* 2 * 3, 2 ** 3 and a*b", "* 2 * 3, 2 ** 3 and a*b"],
    ["```ts\nå\n```", "ts\nå\n"],
    ["**å**", "å"],
    ["", ""],
  ]) expect(unmarked(raw)).toBe(shown);
});

// A thread whose work a restart cut off is saved as failed without an error. Nothing went wrong in it.
test("the list does not call a restart an error", () => {
  const cut = { state: "failed", error: null, unread: true, archived: false, updated: 1 } as Thread;
  expect(shelf(cut)).toBe("you");
  expect(status(cut)).not.toBe("Stopped by an error");
  expect(status(cut)).toBe("Interrupted by a restart");
  expect(status({ ...cut, error: "Something else" })).toBe("Stopped by an error");
});

test("paths are told from the thread's folder", () => {
  expect(inside("C:\\proj\\src\\a.ts", "c:\\proj")).toBe("src\\a.ts");
  expect(inside("C:\\project\\a.ts", "C:\\proj")).toBe("C:\\project\\a.ts");
});

test("errors are told in plain words", () => {
  expect(plain("API Error: 529 overloaded")).toContain("overloaded");
  expect(plain("Invalid API key · Please run /login")).toContain("not signed in");
  for (const msg of ["Claude Code exited unexpectedly: EOF", "Claude Code stängdes oväntat: EOF"]) {
    expect(plain(msg)).toContain("closed unexpectedly");
  }
  expect(plain("något helt okänt")).toBe("");
});

test("the limit is told only when it matters", () => {
  const noon = new Date(2026, 11, 24, 12).getTime();
  const at = noon / 1000 + 3600;
  expect(limit(null)).toBe("");
  expect(limit({ status: "allowed", utilization: 0.4, resetsAt: at, rateLimitType: "five_hour" }, noon)).toBe("");
  expect(limit({ status: "allowed_warning", utilization: 0.8, resetsAt: at, rateLimitType: "five_hour" }, noon)).toBe("80% of your 5-hour Claude limit used. Resets at 13:00.");
  expect(limit({ status: "rejected", resetsAt: at, rateLimitType: "seven_day" }, noon)).toBe("You reached your weekly Claude limit. Resets at 13:00.");
});

test("times", () => {
  expect(when(0, 0)).toBe("now");
  expect(when(new Date(2025, 9, 7).getTime(), new Date(2025, 9, 10).getTime())).toBe("7 Oct");
  expect(took(400)).toBe("1 s");
  expect(took(61_000)).toBe("1 min 1 s");
  const noon = new Date(2026, 11, 24, 12).getTime();
  expect(when(noon - 5 * 60_000, noon)).toBe("5 min");
  expect(when(noon - 20 * 3_600_000, noon)).toBe("Yesterday 16:00");
});

test("a copy is told by its project, and a pull request by its tests", () => {
  const copy = "E:\\Dev\\Styr\\.claude\\worktrees\\glad-ek";
  expect([project(copy), inCopy(copy), project("/dev/styr/"), inCopy("/dev/styr")]).toEqual(["Styr", true, "styr", false]);
  const t = (pr: object, over = {}) => ({ state: "idle", unread: false, archived: false, pr, ...over }) as Thread;
  expect(status(t({ url: "x", state: "OPEN", checks: "failed" }))).toBe("Tests failed");
  expect(status(t({ url: "x", state: "OPEN" }))).toBe("Open pull request");
  expect(status(t({ url: "x", state: "MERGED" }))).toBe("Merged");
});

test("tells a refused sign-in from a service that does not answer", () => {
  const retrying = (status: number | null) => doing({ phase: "retrying", since: 0, tool: { attempt: 2, of: 10, status } });
  expect(retrying(401)).toEqual({ text: "Anthropic refused your sign-in. Retrying", what: "(2 of 10)" });
  expect(retrying(403).text).toContain("sign-in");
  for (const status of [529, 500, null]) expect(retrying(status).text).toBe("Anthropic is not responding. Retrying");
});

test("shows what still runs when the turn is done, after what the user has to do", () => {
  const t = (over: Partial<Thread>) => ({ state: "idle", unread: false, archived: false, background: ["npm run dev"], pr: null, ...over }) as Thread;
  expect([shelf(t({})), status(t({}))]).toEqual(["working", "Running in the background: npm run dev"]);
  expect(leftRunning(t({ background: ["npm run dev", "Review"] }))).toEqual({ text: "2 running in the background:", what: "npm run dev, Review" });
  expect([shelf(t({ unread: true })), status(t({ unread: true }))]).toEqual(["you", "Unread reply"]);
  expect(shelf(t({ archived: true }))).toBe("done");
  expect(shelf(t({ background: [] }))).toBe("rest");
});
