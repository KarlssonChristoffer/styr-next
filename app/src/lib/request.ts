import { changes, type Line } from "./diff";
import type { AskItem, Json } from "./types";

/** One part of what a yes approves. Each is drawn in a box of its own, so no text can pass for the next part. */
export type Part =
  /** The agent's own words about it. */
  | { kind: "why"; text: string }
  | { kind: "command"; text: string }
  | { kind: "plan"; text: string }
  | { kind: "file"; text: string }
  | { kind: "change"; lines: Line[]; everywhere: boolean }
  /** Anything else in the request, under its own name. */
  | { kind: "field"; name: string; text: string };

const isText = (v: unknown): v is string => typeof v === "string";
const written = (v: unknown) => (isText(v) ? v : (JSON.stringify(v, null, 2) ?? ""));
const isEdit = (e: Json) => isText(e?.old_string) && isText(e?.new_string);
/** Whatever is left of an object once the parts that name `told` have been made. Never left out: it can be what matters. */
const rest = (of: Json, ...told: string[]): Part[] =>
  Object.entries(of).filter(([k]) => !told.includes(k)).map(([name, v]) => ({ kind: "field", name, text: written(v) }));
/** One edit. `false` is what happens anyway, so only a change made everywhere is told. */
const edit = (e: Json, ...told: string[]): Part[] => [
  { kind: "change", lines: changes("Edit", e)!, everywhere: e.replace_all === true },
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
    return [...why, { kind: "command", text: of.command }, ...rest(of, "command", "timeout", ...(why.length || of.description === "" ? ["description"] : []))];
  }
  if (isText(of.file_path)) {
    const file: Part = { kind: "file", text: of.file_path };
    if (tool === "Edit" && isEdit(of)) return [file, ...edit(of, "file_path")];
    if (tool === "MultiEdit" && Array.isArray(of.edits) && of.edits.length && of.edits.every(isEdit)) {
      return [file, ...of.edits.flatMap((e: Json) => edit(e)), ...rest(of, "file_path", "edits")];
    }
    if (tool === "Write" && isText(of.content)) return [file, { kind: "change", lines: changes("Write", of)!, everywhere: false }, ...rest(of, "file_path", "content")];
  }
  return rest(of);
}

export interface Question {
  question: string;
  multiSelect: boolean;
  options: { label: string; description: string; /** What the agent is told when this one is chosen. */ answer: string }[];
}

/** The questions as they can be drawn and answered, whatever the agent left out or wrote twice. */
export function questions(input: Json): Question[] {
  const list: Json[] = Array.isArray(input?.questions) ? input.questions : [];
  return list.map((q) => {
    const given: Json[] = Array.isArray(q?.options) ? q.options : [];
    const labels = given.map((o) => written(o?.label ?? o));
    // Two options with the same words need more than the words. All get a number then, so no answer can be taken for another.
    const twice = new Set(labels).size < labels.length;
    return {
      question: written(q?.question ?? ""),
      multiSelect: q?.multiSelect === true,
      options: given.map((o, i) => ({ label: labels[i], description: o?.description ? written(o.description) : "", answer: twice ? `${labels[i]} (option ${i + 1})` : labels[i] })),
    };
  });
}
