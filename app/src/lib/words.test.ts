import { expect, test } from "vitest";
import type { AskItem, Thread, ToolItem } from "./types";
import * as words from "./words";
import { inCopy, outcome, project, answered, byNeed, inside, leave, limit, plain, rule, status, shelf, sum, took, tool, when } from "./words";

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
  const leave = new Map([["a", "you allowed"], ["c", "you denied"], ["f", "waiting for you"], ["g", "you denied"]]);
  expect(words.tally(all, leave)).toEqual({ allowed: 1, denied: 2, waiting: 1, failed: 1, stopped: 1, running: 1 });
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
