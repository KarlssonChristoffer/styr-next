import { expect, test } from "vitest";
import { parts, questions, told } from "./request";

const asked = (tool: string, input: any) => parts({ what: "permission", tool, input });
const field = (name: string, text: string) => ({ kind: "field", name, text });

test("a command is shown with everything it runs with", () => {
  expect(asked("Bash", { command: "npm test", description: "Run tests", timeout: 5000, run_in_background: true })).toEqual([
    { kind: "why", text: "Run tests" }, { kind: "command", text: "npm test" }, field("run_in_background", "true"),
  ]);
});

test("an edit tells when it is made everywhere, one by one", () => {
  const e = { old_string: "a", new_string: "b" };
  const everywhere = (tool: string, input: any) => asked(tool, { file_path: "/x", ...input }).flatMap((p) => (p.kind === "change" ? [p.notes.length > 0] : []));
  expect(everywhere("Edit", { ...e, replace_all: true })).toEqual([true]);
  expect(everywhere("Edit", { ...e, replace_all: false })).toEqual([false]);
  expect(everywhere("MultiEdit", { edits: [e, { ...e, replace_all: true }] })).toEqual([false, true]);
  expect(asked("Edit", { file_path: "/x", ...e, replace_all: "yes", more: 1 }).slice(2)).toEqual([field("replace_all", "yes"), field("more", "1")]);
  expect(asked("MultiEdit", { file_path: "/x", edits: [{ ...e, more: 1 }], other: 2 }).slice(2)).toEqual([field("more", "1"), field("other", "2")]);
});

test("a plan is shown with what it asks leave for", () => {
  const plan = (input: any) => parts({ what: "plan", tool: "ExitPlanMode", input });
  expect(plan({ plan: "Tidy", planFilePath: "/p", allowedPrompts: [{ tool: "Bash", prompt: "run tests" }] })).toEqual([{ kind: "plan", text: "Tidy" }, field("Also allows Bash", "run tests")]);
  const odd = [{ tool: "Bash", prompt: "run tests", more: true }];
  expect(plan({ plan: "Tidy", allowedPrompts: odd })[1]).toEqual(field("allowedPrompts", JSON.stringify(odd, null, 2)));
  expect(plan({ planFilePath: "/p" })).toEqual([field("planFilePath", "/p")]);
});

test("a request in an unknown form shows all of it", () => {
  for (const [tool, input] of [
    ["Bash", { command: ["a"], description: 1 }], ["Edit", { file_path: "/x", old_string: "a" }], ["Write", { file_path: 1, content: "a" }],
    ["MultiEdit", { file_path: "/x", edits: [{ new_string: "a" }] }], ["mcp__a__b", { first: "1\nsecond: 2", second: null }],
  ] as const) expect(asked(tool, input).map((p) => p.kind === "field" && p.name)).toEqual(Object.keys(input));
  expect(asked("mcp__a__b", null)).toEqual([]);
});

test("each choice has an answer of its own, also when the words are the same", () => {
  const answers = (...labels: string[]) => questions({ questions: [{ question: "Which?", options: labels.map((label) => ({ label })) }] })[0].options.map((o) => o.answer);
  expect(answers("Yes", "No")).toEqual(["Yes", "No"]);
  expect(answers("Same", "Same")).toEqual(["Same (option 1)", "Same (option 2)"]);
  expect(new Set(answers("Same", "Same", "Same (option 2)")).size).toBe(3);
});

test("an edit tells of the breaks and the endings that its lines do not show", () => {
  const change = (tool: string, input: any) => asked(tool, { file_path: "/x", ...input })[1] as any;
  const notes = (old_string: string, new_string: string) => change("Edit", { old_string, new_string }).notes;
  expect(notes("a\n", "a")).toEqual(["Removes the line break at the end"]);
  expect(notes("a", "a\n")).toEqual(["Adds a line break at the end"]);
  expect(notes("a\n", "b\n")).toEqual([]);
  expect(change("Write", { content: "a" }).notes).toEqual(["Replaces the whole file if there is one"]);
  const windows = change("Edit", { old_string: "a\r\nb", new_string: "a\r\nc" });
  expect(windows.notes).toEqual(["Windows line endings"]);
  expect(windows.lines.flatMap((l: any) => l.text).some((p: any) => p.code)).toBe(false);
  const turned = change("Edit", { old_string: "a\r\nb", new_string: "a\nb" });
  expect(turned.notes).toEqual([]);
  expect(turned.lines.flatMap((l: any) => l.text.flatMap((p: any) => p.code ?? []))).toEqual(["U+000D"]);
});

test("a limit that is no number is shown", () => {
  expect(asked("Bash", { command: "a", timeout: "marker" })).toContainEqual(field("timeout", "marker"));
});

test("questions with the same words are answered one by one and told together", () => {
  const list = questions({ questions: [{ question: "Go on?" }, { question: "Go on?" }, { question: "Why?" }] });
  expect(new Set(list.map((q) => q.key)).size).toBe(3);
  expect(told(list, { [list[0].key]: "Yes", [list[1].key]: "No", [list[2].key]: "So" })).toEqual({ "Go on?": "Question 1: Yes\nQuestion 2: No", "Why?": "So" });
  const plain = questions({ questions: [{ question: "Why?" }] });
  expect([plain[0].key, told(plain, { "Why?": "So" }), told(plain, {})]).toEqual(["Why?", { "Why?": "So" }, {}]);
});

test("a question that lacks something can still be drawn", () => {
  expect(questions({})).toEqual([]);
  expect(questions({ questions: [{ question: "Which?" }] })).toEqual([{ key: "Which?", question: "Which?", multiSelect: false, options: [] }]);
});
