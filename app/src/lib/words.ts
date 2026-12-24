import type { Activity, AskItem, Item, Json, Thread, ToolItem } from "./types";

/** What a tool does, in words: when only asked for, while it runs, when it is done, and with what. */
export interface Said {
  /** Claims nothing about whether it ran. */
  ask: string;
  now: string;
  done: string;
  what: string;
  /** `what` is code or a file name. */
  code?: boolean;
  /** For summing up several: "read 3 files". */
  group: "read" | "edit" | "run" | "search" | "web" | "agent" | "other";
}

export const sshFolder = (path: string) => /^ssh:\/\/([a-zA-Z0-9][a-zA-Z0-9._-]*)(\/[^\x00-\x1f\x7f-\x9f]*)$/.exec(path);

export function base(path: string) {
  const remote = sshFolder(path);
  if (remote) return remote[1] + " · " + (remote[2].split("/").filter(Boolean).pop() ?? "/");
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/** The name of the project a thread works in, also when it has a working copy of its own there. */
export const project = (cwd: string) => base(cwd.replace(/[\\/]\.claude[\\/]worktrees[\\/].*$/, ""));
export const SEPARATE_COPY = "Separate copy";
export const inCopy = (cwd: string) => /[\\/]\.claude[\\/]worktrees[\\/]/.test(cwd);
/** A path as seen from the thread's folder. */
export function inside(path: string, cwd: string): string {
  const at = cwd.replace(/[\\/]+$/, "");
  return at && path.toLowerCase().startsWith(`${at.toLowerCase()}`) && /[\\/]/.test(path[at.length] ?? "") ? path.slice(at.length + 1) : path;
}

const line = (s: unknown) => String(s ?? "").trim().split("\n")[0];

/** A command's first line, without the walk to its folder that agents begin with. */
export const command = (c: string) => line(c.replace(/^\s*cd\s+("[^"]*"|'[^']*'|\S+)\s*(&&|;)\s*/, ""));

/** The last thing a command said, when it is short enough to be its result: "12 tests passed". */
export function result(t: ToolItem): string {
  if (t.status !== "ok" || !t.output || !/^(Bash|PowerShell)$/.test(t.name)) return "";
  const last = t.output.trim().split("\n").at(-1)?.trim() ?? "";
  return last.length <= 60 && /\p{L}{2}/u.test(last) ? last : "";
}

export function tool(name: string, input: Json = {}): Said {
  const file = base(String(input?.file_path ?? input?.notebook_path ?? input?.path ?? ""));
  switch (name) {
    case "Bash":
    case "PowerShell":
      return input?.description
        ? { ask: "", now: "", done: "", what: line(input.description), group: "run" }
        : { ask: "Run", now: "Running", done: "Ran", what: command(String(input?.command ?? "")), code: true, group: "run" };
    case "BashOutput":
    case "TaskOutput":
    case "Monitor":
      return { ask: "Check command output", now: "Waiting for a command", done: "Checked command output", what: "", group: "run" };
    case "Read":
      return { ask: "Read", now: "Reading", done: "Read", what: file, code: true, group: "read" };
    case "Edit":
    case "MultiEdit":
    case "NotebookEdit":
      return { ask: "Edit", now: "Editing", done: "Edited", what: file, code: true, group: "edit" };
    case "Write":
      return { ask: "Write", now: "Writing", done: "Wrote", what: file, code: true, group: "edit" };
    case "Grep":
      return { ask: "Search for", now: "Searching for", done: "Searched for", what: line(input?.pattern), code: true, group: "search" };
    case "Glob":
      return { ask: "Find files", now: "Finding files", done: "Looked for files", what: line(input?.pattern), code: true, group: "search" };
    case "LS":
      return { ask: "Browse", now: "Browsing", done: "Browsed", what: file, code: true, group: "read" };
    case "WebSearch":
      return { ask: "Search the web for", now: "Searching the web for", done: "Searched the web for", what: line(input?.query), group: "web" };
    case "WebFetch":
      return { ask: "Read page", now: "Reading page", done: "Read page", what: host(input?.url), group: "web" };
    case "Task":
    case "Agent":
      return { ask: "Use a subagent for", now: "Subagent working on", done: "Subagent worked on", what: line(input?.description), group: "agent" };
    case "Skill":
      return { ask: "Use", now: "Using", done: "Used", what: `/${line(input?.skill ?? input?.command)}`, code: true, group: "other" };
    case "TodoWrite":
    case "TaskCreate":
    case "TaskUpdate":
    case "TaskList":
      return { ask: "Update tasks", now: "Updating tasks", done: "Updated tasks", what: line(input?.subject), group: "other" };
    case "ToolSearch":
      return { ask: "Find a tool", now: "Finding a tool", done: "Looked for a tool", what: "", group: "other" };
    case "EnterWorktree":
      return { ask: "Create a worktree", now: "Creating a worktree", done: "Created a worktree", what: line(input?.name), group: "other" };
  }
  const mcp = /^mcp__(.+?)__(.+)$/.exec(name);
  if (mcp) return { ask: "Use", now: "Using", done: "Used", what: `${mcp[2].replaceAll("_", " ")} (${mcp[1].replaceAll("_", " ")})`, group: "other" };
  return { ask: "Use", now: "Using", done: "Used", what: name, group: "other" };
}

function host(url: unknown) {
  try {
    return new URL(String(url)).host;
  } catch {
    return line(url);
  }
}

/** The line that says what the agent does right now. */
export function doing(a: Activity): { text: string; what: string; code?: boolean } {
  switch (a.phase) {
    case "starting":
      return { text: "Starting Claude Code", what: "" };
    case "writing":
      return { text: "Writing", what: "" };
    case "tool": {
      const t = tool(a.tool?.name ?? "", a.tool?.input);
      return { text: t.now, what: t.what, code: t.code };
    }
    case "compacting":
      return { text: "Compacting conversation", what: "" };
    case "retrying":
      return { text: "Anthropic is not responding. Retrying", what: a.tool?.attempt ? `(${a.tool.attempt} of ${a.tool.of ?? "?"})` : "" };
    case "stopping":
      return { text: "Stopping", what: "" };
    default:
      return { text: "Thinking", what: "" };
  }
}

/** Said beside a tool when a question may be about it, but nothing proves that it is. */
export const UNCLEAR = "not finished";

/** The word before what a tool worked with. `leave` is what `decisions` put beside it. */
export function verb(t: ToolItem, leave = ""): string {
  const said = tool(t.name, t.input);
  const held = t.outcome_unknown || leave === "you denied" || leave === "waiting for you" || leave === UNCLEAR;
  if (t.status === "ok") return said.done;
  return t.status === "running" && !held ? said.now : said.ask;
}

/** What an opened tool line says when there is no output to show. */
export function silent(t: ToolItem, leave = ""): string {
  if (t.outcome_unknown) return "Outcome unknown";
  if (t.status === "running") return "";
  if (leave === "you denied") return "Not run";
  if (t.status === "stopped") return "Stopped before completion";
  return t.status === "failed" ? "Failed. No output." : "Done. No output.";
}

/** What a tool was asked for, without the names of fields. */
export function asked(t: ToolItem, cwd: string): string {
  const i = t.input ?? {};
  const known = [inside(i.file_path ?? i.notebook_path ?? "", cwd), i.pattern && `Searched for: ${i.pattern}`, i.path && `Path: ${i.path}`, i.query, i.url, i.prompt, i.skill].filter(Boolean);
  return known.length ? known.join("\n") : Object.values(i).map((v) => (typeof v === "string" ? v : JSON.stringify(v))).join("\n");
}

/** What it printed. Claude Code writes a line of its own when it is stopped; the row says it already. */
export const printed = (t: ToolItem) => (t.status === "stopped" && t.output.length < 200 ? "" : t.output);

/** From when to when the user may have been waited for. Nothing says when a question was answered, only when its tool ended. */
export function waits(items: Item[]): [number, number][] {
  const ends = new Map(items.flatMap((i) => (i.kind === "tool" ? [[i.tool_id, i.ended ?? Infinity] as const] : [])));
  return items.flatMap((i) => (i.kind === "ask" ? [[i.ts, Math.max(i.ts, ends.get(i.tool_id ?? "") ?? 0)] as [number, number]] : []));
}

/** How long a tool took, when that is worth telling and none of it can have been spent waiting for the user. */
export function lasted(t: ToolItem, waits: [number, number][]): string {
  const { ts, ended } = t;
  if (t.outcome_unknown || !ended || ended - ts <= 5000 || waits.some(([from, to]) => from <= ended && to >= ts)) return "";
  return took(ended - ts);
}

const count = (n: number, one: string, many: string) => (n === 1 ? one : many.replace("#", String(n)));

/** What the last command came to. */
export function outcome(tools: ToolItem[]): string {
  const last = tools.findLast((t) => /^(Bash|PowerShell)$/.test(t.name));
  return last ? result(last) : "";
}

/** How the steps in a group stand, `leave` by item number, beside the sentence about those that finished. `allowed` overlaps the others, and `unknown` overlaps every decision. */
export function tally(tools: ToolItem[], leave: Map<number, string>) {
  const n = { allowed: 0, denied: 0, waiting: 0, failed: 0, stopped: 0, running: 0, unfinished: 0, unknown: 0 };
  for (const t of tools) {
    const said = leave.get(t.id) ?? "";
    if (said.startsWith("you allowed")) n.allowed++;
    if (t.outcome_unknown) n.unknown++;
    if (said === "you denied") n.denied++;
    else if ((t.outcome_unknown || t.status === "running") && said === "waiting for you") n.waiting++;
    else if (t.outcome_unknown) continue; // Its own status says nothing about what happened.
    else if (t.status === "running" && said === UNCLEAR) n.unfinished++;
    else if (t.status !== "ok") n[t.status]++;
  }
  return n;
}

/** "Edited app.ts and ran 2 commands", of what finished. What it looked at on the way is left out when it did something. */
export function sum(all: ToolItem[]): string {
  const finished = all.filter((t) => t.status === "ok");
  if (!finished.length) return count(all.length, "1 step", "# steps");
  const group = (t: ToolItem) => tool(t.name, t.input).group;
  const did = finished.filter((t) => !["read", "search"].includes(group(t)));
  const tools = did.some((t) => group(t) === "edit") ? did : finished;
  const by = new Map<Said["group"], ToolItem[]>();
  for (const t of tools) {
    const g = tool(t.name, t.input).group;
    by.set(g, [...(by.get(g) ?? []), t]);
  }
  const files = (list: ToolItem[]) => [...new Set(list.map((t) => base(String(t.input?.file_path ?? t.input?.path ?? ""))))];
  const parts: string[] = [];
  for (const [group, list] of by) {
    const f = files(list);
    if (group === "read") parts.push(count(f.length, `read ${f[0]}`, "read # files"));
    if (group === "edit") parts.push(count(f.length, `edited ${f[0]}`, "edited # files"));
    if (group === "run") parts.push(count(list.length, "ran a command", "ran # commands"));
    if (group === "search") parts.push(count(list.length, "searched the code", "searched the code # times"));
    if (group === "web") parts.push("searched the web");
    if (group === "agent") parts.push(count(list.length, "used a subagent", "used # subagents"));
    if (group === "other") parts.push(count(list.length, "used a tool", "used # tools"));
  }
  // A result says more than how many commands it took.
  if (parts.length > 1 && outcome(all)) parts.splice(0, parts.length, ...parts.filter((p) => !/^ran /.test(p)));
  const text = parts.length > 1 ? `${parts.slice(0, -1).join(", ")} and ${parts.at(-1)}` : (parts[0] ?? "");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** Only confirmed decisions belong beside the tool. */
export function leave(ask: AskItem) {
  if (ask.status === "open") return "waiting for you";
  // A gone request can retain an attempted choice. Answered explains it separately.
  if (ask.status === "gone") return "";
  if (ask.status === "allowed") return ask.answer?.choice === "allow_thread" ? "you allowed in this thread" : "you allowed";
  return ask.status === "denied" && ask.answer ? "you denied" : "";
}

/**
 * What the user said about each tool, by item number, and the questions those rows tell in full. The agent can use a tool ID
 * again, so the ID alone does not say which use was asked about. When nothing else does, the rows tell no decision, and one
 * that has not ended is `UNCLEAR`: it may be held up by the question, so it is not told as running either.
 */
export function decisions(items: Item[]): { beside: Map<number, string>; told: Set<number> } {
  const uses = new Map<string, number>();
  for (const i of items) if (i.kind === "tool") uses.set(i.tool_id, (uses.get(i.tool_id) ?? 0) + 1);
  const only = new Map(items.flatMap((i) => (i.kind === "tool" && uses.get(i.tool_id) === 1 ? [[i.tool_id, i] as const] : [])));
  const latest = new Map<string, ToolItem>();
  const earlierEnd = new Map<string, number>();
  const about = new Map<ToolItem, AskItem[]>();
  for (const i of items) {
    if (i.kind === "tool") {
      const previous = latest.get(i.tool_id);
      if (previous) earlierEnd.set(i.tool_id, Math.max(earlierEnd.get(i.tool_id) ?? 0, previous.ended ?? Infinity));
      latest.set(i.tool_id, i);
    }
    if (i.kind !== "ask" || i.what !== "permission" || !i.tool_id) continue;
    const t = only.get(i.tool_id) ?? latest.get(i.tool_id);
    if (!t || t.name !== i.tool) continue;
    // The server can omit an overlapping use of the same ID. Even a single visible row needs matching
    // arguments. Keep the question separate if another use could still be active or the input was clipped.
    if (i.ts < (earlierEnd.get(i.tool_id) ?? 0) || JSON.stringify(t.input) !== JSON.stringify(i.input)) continue;
    // A tool is asked about before it ends, and one that was denied cannot succeed.
    if (t.ended ? i.ts >= t.ended : t.status !== "running" && !only.has(i.tool_id)) continue;
    if (t.status === "ok" && leave(i) === "you denied") continue;
    about.set(t, [...(about.get(t) ?? []), i]);
  }
  const beside = new Map<number, string>();
  const told = new Set<number>();
  for (const [t, asks] of about) {
    const open = asks.some((a) => a.status === "open");
    const clash = !open && new Set(asks.map(leave).filter(Boolean)).size > 1;
    const said = open ? "waiting for you" : clash ? "" : leave(asks.at(-1)!);
    beside.set(t.id, said);
    if (!clash) for (const a of asks) if (leave(a) === said) told.add(a.id);
  }
  const begun = new Map<string, ToolItem[]>();
  for (const i of items) if (i.kind === "tool" && i.status === "running") begun.set(i.tool_id, [...(begun.get(i.tool_id) ?? []), i]);
  for (const a of items) {
    if (a.kind !== "ask" || a.what !== "permission" || !a.tool_id || told.has(a.id)) continue;
    const said = leave(a);
    if (said !== "waiting for you" && said !== "you denied") continue;
    for (const t of begun.get(a.tool_id) ?? []) {
      // What was denied before a later use began was not about that use. An open question can still be.
      const before = said === "waiting for you" || only.has(t.tool_id) || t.id < a.id;
      if (t.name === a.tool && before && !beside.get(t.id)) beside.set(t.id, UNCLEAR);
    }
  }
  return { beside, told };
}

function attempted(a: AskItem): string {
  if (!a.answer) return "";
  const { message, choice } = a.answer;
  if (message) return ` You wrote “${message}”`;
  if (a.what === "question") return ""; // The card already shows the individual answers.
  if (choice === "allow") return a.what === "plan" ? " You chose “Run plan”." : " You chose “Allow once”.";
  if (choice === "deny") return a.what === "plan" ? " You chose “Reject plan”." : " You chose “Deny”.";
  return choice === "allow_thread" ? " You chose “Allow in this thread”." : "";
}

/** The user's answer to one of several questions, with who said it. */
export function replied(a: AskItem, question: string): string {
  const said = a.answer?.answers?.[question];
  return said ? `${a.status === "gone" ? "Your answer" : "You replied"} ${said}` : "";
}

/** What an answered question left behind, in one line. `alone` when no tool row says what it was about. */
export function answered(a: AskItem, alone = false): string {
  if (a.status === "gone") {
    const subject = a.what === "permission" ? tool(a.tool, a.input).what || a.tool : "";
    if (a.answer) return (subject ? subject + " — " : "") + "Delivery of your answer could not be confirmed." + attempted(a);
    return "Closed without a confirmed answer" + (subject ? " about " + subject : "");
  }
  // A stop also takes back an answer on its way, so the user may have tried to answer.
  const stopped = a.status === "denied" && !a.answer;
  if (a.what === "question") {
    if (stopped) return "Stopped without a confirmed answer";
    if (a.status !== "denied") return "";
    return a.answer?.message ? `You replied: ${a.answer.message}` : "You declined to answer";
  }
  if (a.what === "plan") {
    if (a.status === "allowed") return "You approved the plan";
    if (stopped) return "Stopped without a confirmed answer";
    return a.answer?.message ? `You requested changes: ${a.answer.message}` : "You rejected the plan";
  }
  if (stopped) return `Stopped without a confirmed answer about ${tool(a.tool, a.input).what || a.tool}`;
  const t = tool(a.tool, a.input);
  const what = t.what || a.tool;
  if (a.status === "allowed") return a.answer?.choice === "allow_thread" ? `You allowed ${what} for this thread` : `You allowed ${what}`;
  if (a.status === "denied") {
    if (!a.answer?.message) return `You denied ${what}`;
    return alone ? `You denied ${what} and replied: ${a.answer.message}` : `You replied: ${a.answer.message}`;
  }
  return `No confirmed answer about ${what}`;
}

/** What "allow in this thread" would let through, as Claude Code itself puts it. */
export function rule(rules: Json[]): string {
  const parts = rules.flatMap((r) => {
    if (r.type === "addRules") return (r.rules ?? []).map((x: Json) => {
      const c = x.ruleContent && String(x.ruleContent);
      if (!c) return `any use of ${x.toolName}`;
      if (/^(Bash|PowerShell)$/.test(x.toolName)) return /:?\*$/.test(c) ? `all commands starting with ${c.replace(/\s*:?\*$/, "")}` : `the command ${c}`;
      const where = c.replace(/^\/\/(\w)\//, "$1:/");
      if (x.toolName === "Read") return `read ${where}`;
      if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(x.toolName)) return `edit ${where}`;
      if (x.toolName === "WebFetch") return `read pages on ${c.replace(/^domain:/, "")}`;
      return `${x.toolName} with ${c}`;
    });
    if (r.type === "addDirectories") return (r.directories ?? []).map((d: string) => `folder ${d}`);
    if (r.type === "setMode") return ["all file edits"];
    return [];
  });
  return parts.join(", ");
}

export const MODES: Record<string, { name: string; about: string }> = {
  default: { name: "Ask first", about: "Ask before editing files or running commands" },
  acceptEdits: { name: "Allow edits", about: "Edit files without asking. Ask before running commands." },
  auto: { name: "Auto", about: "Ask only when something looks risky" },
  plan: { name: "Plan first", about: "Read files and draft a plan for your approval" },
};

/** A reply without its marks for bold and code, as `unmarked` in server/src/model.rs. A star used as a sign stays. */
export function unmarked(text: string): string {
  const [space, letter] = [/^\s?$/, /[\p{L}\p{N}]/u];
  return text.replace(/`|\*+/g, (mark, at: number) => {
    const sides = [text[at - 1] ?? "", text[at + mark.length] ?? ""];
    return mark !== "`" && (sides.every((s) => space.test(s)) || (mark === "*" && sides.every((s) => letter.test(s)))) ? mark : "";
  });
}

/** Where a thread belongs in the list. */
export function shelf(t: Thread): "you" | "working" | "rest" | "done" {
  if (t.archived) return "done";
  if (t.state === "needs_you" || t.state === "failed" || (t.state === "idle" && (t.unread || t.question || t.unsent))) return "you";
  return t.state === "working" ? "working" : "rest";
}

/** The amber light in the list: the thread asks something of the user, not only to be read. */
export const asksUser = (t: Thread): boolean => !t.archived && (t.state === "needs_you" || (t.state === "failed" && !t.error) || (t.state === "idle" && !!(t.unsent || t.question)));

/** Those that cannot go on without an answer first, then what broke, then what is only to be read. */
export function byNeed(a: Thread, b: Thread): number {
  const need = (t: Thread) => (t.state === "needs_you" || t.unsent ? 0 : t.state === "failed" ? 1 : t.question ? 2 : 3);
  return need(a) - need(b) || b.updated - a.updated;
}

/** How the tests on a pull request stand. */
export const TESTS: Record<string, string> = { running: "Tests running", passed: "Tests passed", failed: "Tests failed" };

export function status(t: Thread): string {
  if (t.state === "needs_you") return wants(t);
  // A turn that fails always has an error. Only a restart leaves the thread failed without one.
  if (t.state === "failed") return t.error ? cause(t.error) : "Interrupted by a restart";
  if (t.state === "working") {
    const d = t.activity ? doing(t.activity) : { text: "Working", what: "" };
    return `${d.text} ${d.what}`.trim();
  }
  if (t.unsent) return t.unsent > 1 ? `${t.unsent} messages need review` : "One message needs review";
  if (t.question && !t.archived) return t.question;
  if (t.unread) return "Unread reply";
  return t.archived || t.pr?.state !== "OPEN" ? (t.pr?.state === "MERGED" ? "Merged" : "") : (TESTS[t.pr.checks ?? ""] ?? "Open pull request");
}

/** What an agent waits for, in the list and in a notification. */
export function wants(t: Thread): string {
  const w = t.wants;
  if (w?.what === "question") return w.text || "Question for you";
  if (w?.what === "plan") return "Review plan";
  if (w?.what === "permission") {
    if (/^(Edit|MultiEdit|Write|NotebookEdit)$/.test(w.tool)) return `Edit ${base(w.text)}?`;
    return `${w.tool === "WebFetch" ? "Read " : ""}${w.text.replace(/[.?]$/, "")}?`;
  }
  return "Waiting for your reply";
}

/** What went wrong, for someone who has not read Anthropic's error codes. */
export function plain(raw: string): string {
  const has = (r: RegExp) => r.test(raw);
  if (has(/\b529\b|overloaded/i)) return "Claude is overloaded. Your message is saved. Try again shortly.";
  if (has(/usage limit|limit reached|hit your .*limit|\b429\b|rate.?limit/i)) return "You reached your Claude usage limit.";
  if (has(/\b401\b|authenticat|log ?in|oauth|api key/i)) return "Claude Code is not signed in. Run claude in a terminal, sign in and try again.";
  if (has(/prompt is too long|context.*(limit|window)/i)) return "This conversation is too long. Type /compact to shorten it or start a new thread.";
  if (has(/ENOTFOUND|ECONN|ETIMEDOUT|network|connection|fetch failed/i)) return "Cannot reach Anthropic. Check your connection and try again.";
  if (has(/API Error: 5\d\d|\b50[0-4]\b/i)) return "Anthropic is having trouble. Try again shortly.";
  if (has(/stängdes oväntat|exited unexpectedly/i)) return "Claude Code closed unexpectedly. You can resume this thread.";
  return "";
}

/** The same in a few words, for the list. */
function cause(raw: string): string {
  const said = plain(raw);
  if (/overloaded/.test(said)) return "Claude is overloaded";
  if (/usage limit/.test(said)) return "Usage limit reached";
  if (/signed in/.test(said)) return "Not signed in";
  if (/too long/.test(said)) return "Conversation too long";
  if (/Cannot reach/.test(said)) return "Cannot reach Anthropic";
  if (/closed/.test(said)) return "Claude Code closed";
  return "Stopped by an error";
}

/** Sent by "Try again". Identical text can also be typed by the user. */
export const GO_ON = "Continue where you left off.";

/** A line about Claude's limits, only when one is close or reached. */
export function limit(l: Json, now = Date.now()): string {
  if (!l?.resetsAt || l.resetsAt * 1000 < now || (l.status === "allowed" && !(l.utilization >= 0.75))) return "";
  const which = l.rateLimitType === "five_hour" ? "5-hour" : "weekly";
  const at = new Date(l.resetsAt * 1000);
  const clock = at.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  const back = at.getTime() - now < 86_400_000 ? `at ${clock}` : at.toLocaleDateString("en-GB", { weekday: "long", day: "numeric", month: "short" }).replace(/\.$/, "");
  if (l.status === "rejected") return `You reached your ${which} Claude limit. Resets ${back}.`;
  return `${Math.round((l.utilization ?? 0) * 100)}% of your ${which} Claude limit used. Resets ${back}.`;
}

export function took(ms: number): string {
  const s = Math.max(1, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m} min ${s % 60} s` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** "5 min ago", "now", "Yesterday 16:00" */
export function ago(ts: number, now = Date.now()): string {
  const w = when(ts, now);
  return / min$/.test(w) ? `${w} ago` : w;
}

export function when(ts: number, now = Date.now()): string {
  const m = Math.floor((now - ts) / 60_000);
  if (m < 1) return "now";
  if (m < 60) return `${m} min`;
  const d = new Date(ts);
  const time = d.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  if (ts >= midnight) return time;
  if (ts >= midnight - 86_400_000) return `Yesterday ${time}`;
  return d.toLocaleDateString("en-GB", { day: "numeric", month: "short" }).replace(/\.$/, "");
}
