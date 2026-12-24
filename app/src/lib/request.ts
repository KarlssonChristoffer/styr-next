import { diff, type Line } from "./diff";
import { split, windows, type Piece } from "./shown";
import type { AskItem, Json } from "./types";

/** One part of what a yes approves. Each is drawn in a box of its own, so no text can pass for the next part. */
export type Part =
  /** The agent's own words about it. */
  | { kind: "why"; text: string }
  | { kind: "command"; text: string }
  | { kind: "plan"; text: string }
  | { kind: "file"; text: string }
  /** Its lines, and in words what they do not tell. */
  | { kind: "change"; lines: { sign: Line["sign"]; text: Piece[] }[]; notes: string[] }
  /** Anything else in the request, under its own name. */
  | { kind: "field"; name: string; text: string };

const isText = (v: unknown): v is string => typeof v === "string";
const written = (v: unknown) => (isText(v) ? v : (JSON.stringify(v, null, 2) ?? ""));
const isEdit = (e: Json) => isText(e?.old_string) && isText(e?.new_string);
/** Whatever is left of an object once the parts that name `told` have been made. Never left out: it can be what matters. */
const rest = (of: Json, ...told: string[]): Part[] =>
  Object.entries(of).filter(([k]) => !told.includes(k)).map(([name, v]) => ({ kind: "field", name, text: written(v) }));
function change(before: string, after: string, notes: string[]): Part {
  // Told once and not on every line, but only when both sides agree. Otherwise the line endings are what changes.
  if (windows(before + "\r\n" + after) && /\r\n/.test(before + after)) {
    [before, after] = [before.replaceAll("\r\n", "\n"), after.replaceAll("\r\n", "\n")];
    notes = [...notes, "Windows line endings"];
  }
  const lines = diff(before, after);
  const text = split(lines.map((l) => l.text));
  return { kind: "change", lines: lines.map(({ sign }, i) => ({ sign, text: text[i] })), notes };
}
/** One edit. `false` is what `replace_all` is anyway, so only a change made everywhere is told. */
const edit = (e: Json, ...told: string[]): Part[] => [
  change(e.old_string, e.new_string, [
    ...(e.replace_all === true ? ["Replaces every match in the file"] : []),
    // The lines are drawn without their breaks, and one that goes makes two lines into one.
    ...(e.old_string.endsWith("\n") === e.new_string.endsWith("\n") ? [] : [e.new_string.endsWith("\n") ? "Adds a line break at the end" : "Removes the line break at the end"]),
  ]),
  ...rest(e, "old_string", "new_string", ...(typeof e.replace_all === "boolean" ? ["replace_all"] : []), ...told),
];

/** Everything a yes approves, in the order to read it. A request in an unknown form is all fields. */
export function parts({ what, tool, input }: Pick<AskItem, "what" | "tool" | "input">): Part[] {
  const of: Json = input ?? {};
  if (what === "plan" && isText(of.plan)) {
    const asks = of.allowedPrompts;
    const known = Array.isArray(asks) && asks.every((a) => isText(a?.tool) && isText(a?.prompt) && Object.keys(a).length === 2);
    return [
      { kind: "plan", text: of.plan },
      ...(known ? asks.map((a: Json): Part => ({ kind: "field", name: `Also allows ${a.tool}`, text: a.prompt })) : []),
      // The engine adds where it keeps the plan. What it says is what gets approved.
      ...rest(of, "plan", "planFilePath", ...(known ? ["allowedPrompts"] : [])),
    ];
  }
  if (/^(Bash|PowerShell)$/.test(tool) && isText(of.command)) {
    const why: Part[] = isText(of.description) && of.description ? [{ kind: "why", text: of.description }] : [];
    return [...why, { kind: "command", text: of.command }, ...rest(of, "command", ...(typeof of.timeout === "number" ? ["timeout"] : []), ...(why.length || of.description === "" ? ["description"] : []))];
  }
  if (isText(of.file_path)) {
    const file: Part = { kind: "file", text: of.file_path };
    if (tool === "Edit" && isEdit(of)) return [file, ...edit(of, "file_path")];
    if (tool === "MultiEdit" && Array.isArray(of.edits) && of.edits.length && of.edits.every(isEdit)) {
      return [file, ...of.edits.flatMap((e: Json) => edit(e)), ...rest(of, "file_path", "edits")];
    }
    if (tool === "Write" && isText(of.content)) return [file, change("", of.content, ["Replaces the whole file if there is one"]), ...rest(of, "file_path", "content")];
  }
  return rest(of);
}

export interface Question {
  /** Its own among the questions, also when two have the same words. */
  key: string;
  question: string;
  multiSelect: boolean;
  options: { label: string; description: string; /** What the agent is told when this one is chosen. */ answer: string }[];
}

/** The questions as they can be drawn and answered, whatever the agent left out or wrote twice. */
export function questions(input: Json): Question[] {
  const list: Json[] = Array.isArray(input?.questions) ? input.questions : [];
  const asked = list.map((q) => written(q?.question ?? ""));
  return list.map((q, at) => {
    const given: Json[] = Array.isArray(q?.options) ? q.options : [];
    const labels = given.map((o) => written(o?.label ?? o));
    // Two options with the same words need more than the words. All get a number then, so no answer can be taken for another.
    const twice = new Set(labels).size < labels.length;
    return {
      key: new Set(asked).size < asked.length ? `${asked[at]} (question ${at + 1})` : asked[at],
      question: asked[at],
      multiSelect: q?.multiSelect === true,
      options: given.map((o, i) => ({ label: labels[i], description: o?.description ? written(o.description) : "", answer: twice ? `${labels[i]} (option ${i + 1})` : labels[i] })),
    };
  });
}

/** The answers by key, as the agent gets them: by the words of the question. Questions with the same words share one answer that names each. */
export function told(list: Question[], given: Record<string, string>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const { question } of list) {
    const same = list.flatMap((q, i) => (q.question === question && q.key in given ? [{ at: i + 1, said: given[q.key] }] : []));
    const alone = list.filter((q) => q.question === question).length === 1;
    if (same.length) out[question] = alone ? same[0].said : same.map((s) => `Question ${s.at}: ${s.said}`).join("\n");
  }
  return out;
}

/** Whether the answers a request closed with have this one, as `told` wrote it. */
export function arrived(input: Json, shown: Record<string, string>, given: Record<string, string>, key: string): boolean {
  const asked = questions(input);
  const words = asked.find((q) => q.key === key)?.question ?? key;
  return shown[words] === (told(asked, given)[words] ?? given[key]);
}
