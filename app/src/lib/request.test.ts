import { expect, test } from "vitest";
import { parts, questions } from "./request";

const asked = (tool: string, input: any) => parts({ what: "permission", tool, input });
const field = (name: string, text: string) => ({ kind: "field", name, text });

test("a command is shown with everything it runs with", () => {
  expect(asked("Bash", { command: "npm test", description: "Run tests", timeout: 5, run_in_background: true })).toEqual([
    { kind: "why", text: "Run tests" }, { kind: "command", text: "npm test" }, field("run_in_background", "true"),
  ]);
});

test("an edit tells when it is made everywhere, one by one", () => {
  const e = { old_string: "a", new_string: "b" };
  const everywhere = (tool: string, input: any) => asked(tool, { file_path: "/x", ...input }).flatMap((p) => (p.kind === "change" ? [p.everywhere] : []));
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

test("a question that lacks something can still be drawn", () => {
  expect(questions({})).toEqual([]);
  expect(questions({ questions: [{ question: "Which?" }] })).toEqual([{ question: "Which?", multiSelect: false, options: [] }]);
});
