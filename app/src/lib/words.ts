import type { Activity, AskItem, Json, Thread, ToolItem } from "./types";

/** What a tool does, in words: while it runs, when it is done, and with what. */
export interface Said {
  now: string;
  done: string;
  what: string;
  /** `what` when it is done, where that is said in another way. */
  did?: string;
  /** `what` is code or a file name. */
  code?: boolean;
  /** For summing up several: "läste 3 filer". */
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
export const inCopy = (cwd: string) => /[\\/]\.claude[\\/]worktrees[\\/]/.test(cwd);
/** A path as seen from the thread's folder. */
export function inside(path: string, cwd: string): string {
  const at = cwd.replace(/[\\/]+$/, "");
  return at && path.toLowerCase().startsWith(`${at.toLowerCase()}`) && /[\\/]/.test(path[at.length] ?? "") ? path.slice(at.length + 1) : path;
}

const line = (s: unknown) => String(s ?? "").trim().split("\n")[0];

/** A command's first line, without the walk to its folder that agents begin with. */
export const command = (c: string) => line(c.replace(/^\s*cd\s+("[^"]*"|'[^']*'|\S+)\s*(&&|;)\s*/, ""));

const PAST: Record<string, string> = { Kör: "Körde", Bygg: "Byggde", Läs: "Läste", Sök: "Sökte", Skriv: "Skrev", Gör: "Gjorde", Ta: "Tog", Lägg: "Lade", Byt: "Bytte", Slå: "Slog" };
/** "Kör testerna" → "Körde testerna". Agents say what a command is for as an order. Other words are left as they are. */
export function past(said: string): string {
  return said.replace(/^[A-ZÅÄÖ][a-zåäö]+(?= )/, (w) => PAST[w] ?? (/[a-zåäö]{2}a$/.test(w) ? `${w}de` : w));
}

/** The last thing a command said, when it is short enough to be its result: "12 tester gick igenom". */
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
        ? { now: "", done: "", what: line(input.description), did: past(line(input.description)), group: "run" }
        : { now: "Kör", done: "Körde", what: command(String(input?.command ?? "")), code: true, group: "run" };
    case "BashOutput":
    case "TaskOutput":
    case "Monitor":
      return { now: "Väntar på ett kommando", done: "Läste av ett kommando", what: "", group: "run" };
    case "Read":
      return { now: "Läser", done: "Läste", what: file, code: true, group: "read" };
    case "Edit":
    case "MultiEdit":
    case "NotebookEdit":
      return { now: "Ändrar", done: "Ändrade", what: file, code: true, group: "edit" };
    case "Write":
      return { now: "Skriver", done: "Skrev", what: file, code: true, group: "edit" };
    case "Grep":
      return { now: "Söker efter", done: "Sökte efter", what: line(input?.pattern), code: true, group: "search" };
    case "Glob":
      return { now: "Letar efter filer", done: "Letade efter filer", what: line(input?.pattern), code: true, group: "search" };
    case "LS":
      return { now: "Tittar i", done: "Tittade i", what: file, code: true, group: "read" };
    case "WebSearch":
      return { now: "Söker på nätet efter", done: "Sökte på nätet efter", what: line(input?.query), group: "web" };
    case "WebFetch":
      return { now: "Läser webbsidan", done: "Läste webbsidan", what: host(input?.url), group: "web" };
    case "Task":
    case "Agent":
      return { now: "En medhjälpare arbetar med", done: "En medhjälpare arbetade med", what: line(input?.description), group: "agent" };
    case "Skill":
      return { now: "Använder", done: "Använde", what: `/${line(input?.skill ?? input?.command)}`, code: true, group: "other" };
    case "TodoWrite":
    case "TaskCreate":
    case "TaskUpdate":
    case "TaskList":
      return { now: "Uppdaterar sin lista", done: "Uppdaterade sin lista", what: line(input?.subject), group: "other" };
    case "ToolSearch":
      return { now: "Letar fram ett verktyg", done: "Letade fram ett verktyg", what: "", group: "other" };
    case "EnterWorktree":
      return { now: "Gör en egen arbetskopia", done: "Gjorde en egen arbetskopia", what: line(input?.name), group: "other" };
  }
  const mcp = /^mcp__(.+?)__(.+)$/.exec(name);
  if (mcp) return { now: "Använder", done: "Använde", what: `${mcp[2].replaceAll("_", " ")} (${mcp[1].replaceAll("_", " ")})`, group: "other" };
  return { now: "Använder", done: "Använde", what: name, group: "other" };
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
      return { text: "Startar Claude Code", what: "" };
    case "writing":
      return { text: "Skriver", what: "" };
    case "tool": {
      const t = tool(a.tool?.name ?? "", a.tool?.input);
      return { text: t.now, what: t.what, code: t.code };
    }
    case "compacting":
      return { text: "Kortar ner det långa samtalet", what: "" };
    case "retrying":
      return { text: "Anthropic svarar inte. Försöker igen", what: a.tool?.attempt ? `(${a.tool.attempt} av ${a.tool.of ?? "?"})` : "" };
    case "stopping":
      return { text: "Stoppar", what: "" };
    default:
      return { text: "Tänker", what: "" };
  }
}

const count = (n: number, one: string, many: string) => (n === 1 ? one : many.replace("#", String(n)));

/** What the last command came to. */
export function outcome(tools: ToolItem[]): string {
  const last = tools.findLast((t) => /^(Bash|PowerShell)$/.test(t.name));
  return last ? result(last) : "";
}

/** "Ändrade app.ts och körde 2 kommandon". What it looked at on the way is left out when it did something. */
export function sum(all: ToolItem[]): string {
  const group = (t: ToolItem) => tool(t.name, t.input).group;
  const did = all.filter((t) => !["read", "search"].includes(group(t)));
  const tools = did.some((t) => group(t) === "edit") ? did : all;
  const by = new Map<Said["group"], ToolItem[]>();
  for (const t of tools) {
    const g = tool(t.name, t.input).group;
    by.set(g, [...(by.get(g) ?? []), t]);
  }
  const files = (list: ToolItem[]) => [...new Set(list.map((t) => base(String(t.input?.file_path ?? t.input?.path ?? ""))))];
  const parts: string[] = [];
  for (const [group, list] of by) {
    const f = files(list);
    if (group === "read") parts.push(count(f.length, `läste ${f[0]}`, "läste # filer"));
    if (group === "edit") parts.push(count(f.length, `ändrade ${f[0]}`, "ändrade # filer"));
    if (group === "run") parts.push(count(list.length, "körde ett kommando", "körde # kommandon"));
    if (group === "search") parts.push(count(list.length, "sökte i koden", "sökte # gånger i koden"));
    if (group === "web") parts.push("tittade på nätet");
    if (group === "agent") parts.push(count(list.length, "tog hjälp av en medhjälpare", "tog hjälp av # medhjälpare"));
    if (group === "other") parts.push(count(list.length, "använde ett verktyg", "använde # verktyg"));
  }
  // A result says more than how many commands it took.
  if (parts.length > 1 && outcome(all)) parts.splice(0, parts.length, ...parts.filter((p) => !/^körde /.test(p)));
  const text = parts.length > 1 ? `${parts.slice(0, -1).join(", ")} och ${parts.at(-1)}` : (parts[0] ?? "");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** What an answered question left behind, in one line. */
export function answered(a: AskItem): string {
  const stopped = a.status === "denied" && !a.answer;
  if (a.what === "question") return stopped ? "Du stoppade innan du svarade" : a.status === "gone" ? "Agenten väntar inte längre på svaret" : "";
  if (a.what === "plan") {
    if (a.status === "allowed") return "Du godkände den";
    if (a.status === "gone") return "Agenten väntar inte längre på svaret";
    if (stopped) return "Du stoppade innan du svarade";
    return a.answer?.message ? `Du ville ändra: ${a.answer.message}` : "Du sa nej till den";
  }
  if (stopped) return `Du stoppade innan du svarade om ${tool(a.tool, a.input).what || a.tool}`;
  const t = tool(a.tool, a.input);
  const what = t.what || a.tool;
  if (a.status === "allowed") return a.answer?.choice === "allow_thread" ? `Du tillät ${what}, även framöver i tråden` : `Du tillät ${what}`;
  if (a.status === "denied") return a.answer?.message ? `Du svarade: ${a.answer.message}` : `Du nekade ${what}`;
  return `Agenten väntar inte längre på svar om ${what}`;
}

/** What "tillåt i den här tråden" would let through, as Claude Code itself puts it. */
export function rule(rules: Json[]): string {
  const parts = rules.flatMap((r) => {
    if (r.type === "addRules") return (r.rules ?? []).map((x: Json) => {
      const c = x.ruleContent && String(x.ruleContent);
      if (!c) return `allt med ${x.toolName}`;
      if (/^(Bash|PowerShell)$/.test(x.toolName)) return /:?\*$/.test(c) ? `alla kommandon som börjar med ${c.replace(/\s*:?\*$/, "")}` : `kommandot ${c}`;
      const where = c.replace(/^\/\/(\w)\//, "$1:/");
      if (x.toolName === "Read") return `läsa ${where}`;
      if (/^(Edit|Write|MultiEdit|NotebookEdit)$/.test(x.toolName)) return `ändra ${where}`;
      if (x.toolName === "WebFetch") return `läsa webbsidor på ${c.replace(/^domain:/, "")}`;
      return `${x.toolName} med ${c}`;
    });
    if (r.type === "addDirectories") return (r.directories ?? []).map((d: string) => `mappen ${d}`);
    if (r.type === "setMode") return ["alla filändringar"];
    return [];
  });
  return parts.join(", ");
}

export const MODES: Record<string, { name: string; about: string }> = {
  default: { name: "Fråga först", about: "Frågar innan den ändrar filer eller kör kommandon" },
  acceptEdits: { name: "Ändra filer fritt", about: "Ändrar filer utan att fråga, men frågar om kommandon" },
  auto: { name: "Kör själv", about: "Frågar bara när något ser riskabelt ut" },
  plan: { name: "Planera först", about: "Läser och skriver en plan som du godkänner" },
};

/** Where a thread belongs in the list. */
export function shelf(t: Thread): "you" | "working" | "rest" | "done" {
  if (t.archived) return "done";
  if (t.state === "needs_you" || t.state === "failed" || (t.state === "idle" && (t.unread || t.question || t.unsent))) return "you";
  return t.state === "working" ? "working" : "rest";
}

/** Those that cannot go on without an answer first, then what broke, then what is only to be read. */
export function byNeed(a: Thread, b: Thread): number {
  const need = (t: Thread) => (t.state === "needs_you" || t.unsent ? 0 : t.state === "failed" ? 1 : t.question ? 2 : 3);
  return need(a) - need(b) || b.updated - a.updated;
}

/** How the tests on a pull request stand. */
export const TESTS: Record<string, string> = { running: "Testerna körs", passed: "Testerna är gröna", failed: "Testerna misslyckades" };

export function status(t: Thread): string {
  if (t.state === "needs_you") return wants(t);
  if (t.state === "failed") return cause(t.error ?? "");
  if (t.state === "working") {
    const d = t.activity ? doing(t.activity) : { text: "Arbetar", what: "" };
    return `${d.text} ${d.what}`.trim();
  }
  if (t.unsent) return t.unsent > 1 ? `${t.unsent} oskickade meddelanden` : "Ett oskickat meddelande";
  if (t.question && !t.archived) return t.question;
  if (t.unread) return "Svar att läsa";
  return t.archived || t.pr?.state !== "OPEN" ? (t.pr?.state === "MERGED" ? "Inlagd" : "") : (TESTS[t.pr.checks ?? ""] ?? "Pull request öppen");
}

/** What an agent waits for, in the list and in a notification. */
export function wants(t: Thread): string {
  const w = t.wants;
  if (w?.what === "question") return w.text || "En fråga till dig";
  if (w?.what === "plan") return "Plan att godkänna";
  if (w?.what === "permission") {
    if (/^(Edit|MultiEdit|Write|NotebookEdit)$/.test(w.tool)) return `Ändra ${base(w.text)}?`;
    return `${w.tool === "WebFetch" ? "Läsa " : ""}${w.text.replace(/[.?]$/, "")}?`;
  }
  return "Väntar på ditt svar";
}

/** What went wrong, for someone who has not read Anthropic's error codes. */
export function plain(raw: string): string {
  const has = (r: RegExp) => r.test(raw);
  if (has(/\b529\b|overloaded/i)) return "Claude är överbelastat just nu. Det du skrev är kvar, så försök igen om en stund.";
  if (has(/usage limit|limit reached|hit your .*limit|\b429\b|rate.?limit/i)) return "Gränsen i din Claude-plan är nådd för tillfället.";
  if (has(/\b401\b|authenticat|log ?in|oauth|api key/i)) return "Claude Code är inte inloggat. Kör claude i en terminal, logga in och försök igen.";
  if (has(/prompt is too long|context.*(limit|window)/i)) return "Samtalet har blivit för långt. Skriv /compact för att korta ner det, eller börja en ny tråd.";
  if (has(/ENOTFOUND|ECONN|ETIMEDOUT|network|connection|fetch failed/i)) return "Ingen kontakt med Anthropic. Kolla nätet och försök igen.";
  if (has(/API Error: 5\d\d|\b50[0-4]\b/i)) return "Något är fel hos Anthropic just nu. Försök igen om en stund.";
  if (has(/stängdes oväntat/)) return "Claude Code stängdes mitt i arbetet. Tråden är kvar och kan fortsätta.";
  return "";
}

/** The same in a few words, for the list. */
function cause(raw: string): string {
  const said = plain(raw);
  if (/överbelastat/.test(said)) return "Claude är överbelastat";
  if (/plan är nådd/.test(said)) return "Gränsen är nådd";
  if (/inloggat/.test(said)) return "Inte inloggat";
  if (/för långt/.test(said)) return "Samtalet är för långt";
  if (/Ingen kontakt/.test(said)) return "Ingen kontakt med Anthropic";
  if (/stängdes/.test(said)) return "Claude Code stängdes";
  return "Avbröts av ett fel";
}

/** Sent by "Försök igen". Shown as what the user did, not as words they never wrote. */
export const GO_ON = "Fortsätt där du var.";

/** A line about Claude's limits, only when one is close or reached. */
export function limit(l: Json, now = Date.now()): string {
  if (!l?.resetsAt || l.resetsAt * 1000 < now || (l.status === "allowed" && !(l.utilization >= 0.75))) return "";
  const which = l.rateLimitType === "five_hour" ? "5-timmarsgräns" : "veckogräns";
  const at = new Date(l.resetsAt * 1000);
  const clock = at.toLocaleTimeString("sv-SE", { hour: "2-digit", minute: "2-digit" });
  const back = at.getTime() - now < 86_400_000 ? `kl. ${clock}` : at.toLocaleDateString("sv-SE", { weekday: "long", day: "numeric", month: "short" }).replace(/\.$/, "");
  if (l.status === "rejected") return `Claudes ${which} är nådd. Den öppnar igen ${back}.`;
  return `${Math.round((l.utilization ?? 0) * 100)} % av Claudes ${which} är använd. Den börjar om ${back}.`;
}

export function took(ms: number): string {
  const s = Math.max(1, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m} min ${s % 60} s` : `${Math.floor(m / 60)} h ${m % 60} min`;
}

/** "för 5 min sedan", "nu", "i går 16:00" */
export function ago(ts: number, now = Date.now()): string {
  const w = when(ts, now);
  return / min$/.test(w) ? `för ${w} sedan` : w;
}

export function when(ts: number, now = Date.now()): string {
  const m = Math.floor((now - ts) / 60_000);
  if (m < 1) return "nu";
  if (m < 60) return `${m} min`;
  const d = new Date(ts);
  const time = d.toLocaleTimeString("sv-SE", { hour: "2-digit", minute: "2-digit" });
  const midnight = new Date(now).setHours(0, 0, 0, 0);
  if (ts >= midnight) return time;
  if (ts >= midnight - 86_400_000) return `i går ${time}`;
  return d.toLocaleDateString("sv-SE", { day: "numeric", month: "short" }).replace(/\.$/, "");
}
