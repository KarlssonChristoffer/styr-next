import { expect, test } from "vitest";
import { compared, headline, kind, remarks, why, type Changes, type ChangedFile } from "./changes";
import { patch, visible } from "./diff";

const all = (more: Partial<Changes> = {}): Changes => ({ since: "start", at: Date.UTC(2026, 0, 2, 12), commit: "abc1234", total: 0, plus: 0, minus: 0, before: 0, files: [], ...more });
const file = (more: Partial<ChangedFile> = {}): ChangedFile => ({ path: "a.txt", kind: "changed", plus: 1, minus: 1, ...more });
const shown = (text: string) => patch(text).map((l) => l.sign + l.text);

test("the lines of a file, with where each part begins", () => {
  expect(shown("@@ -1,2 +1,2 @@\n a\n-b\n+c\n@@ -40 +41,2 @@ fn x() {\n d\n+--- e\n")).toEqual([" a", "-b", "+c", "@Line 41", " d", "+--- e"]);
  expect(shown("@@ -1 +1 @@\n-a\n+b\n\\ No newline at end of file\n")).toEqual(["-a", "+b", "@No line break at the end"]);
});

test("Windows line ends are only shown when they are what changed", () => {
  expect(shown("@@ -1,2 +1,2 @@\n a\r\n-b\r\n+c\r\n")).toEqual([" a", "-b", "+c"]);
  expect(shown("@@ -1 +1 @@\n-a\r\n+a\n")).toEqual(["-a␍", "+a"]);
});

test("nothing in a file or a name can pass for something else", () => {
  expect(visible("a\u202Etxt.exe\u0007\u200B")).toBe("a⟨U+202E⟩txt.exe⟨U+0007⟩⟨U+200B⟩");
  expect(visible("en\tåäö 👩‍🚀")).toBe("en\tåäö 👩‍🚀");
  expect(shown("@@ -0,0 +1 @@\n+x\u2066y\n")).toEqual(["+x⟨U+2066⟩y"]);
});

test("the quiet line", () => {
  expect(headline(all())).toBe("No changed files");
  expect(headline(all({ total: 1 }))).toBe("1 changed file");
  expect(headline(all({ total: 3, mixed: 1 }))).toBe("3 changed files, 1 also changed before");
  expect(headline(all({ total: 2, since: "commit" }))).toBe("2 uncommitted files");
  // What cannot be told apart is not claimed, already here.
  for (const unsure of [{ moved: true }, { lost: 1 }]) expect(headline(all({ total: 2, ...unsure }))).toMatch(/may include earlier work/);
  expect(headline(all({ total: 2500, more_new: true }))).toBe("At least 2500 changed files");
});

test("says what is compared, and never that earlier work is the agent's", () => {
  expect(compared(all({ since: "branch" }))[0]).toMatch(/where this thread's branch began \(abc1234\)/);
  expect(compared(all())[0]).toMatch(/how this folder looked when the agent started, 2 Jan.*Changes made by you or others since then are included/);
  expect(compared(all({ since: "commit" }))[0]).toMatch(/does not know .* may be from before/);
  expect(compared(all({ since: "commit", commit: undefined }))[0]).not.toMatch(/last commit/);
  expect(compared(all({ before: 2 })).join()).toMatch(/2 files .* left out/);
  expect(compared(all({ total: 600, files: [file()] })).join()).toMatch(/first 1 of 600/);
  for (const key of ["moved", "part", "more_new"] as const) expect(compared(all({ [key]: true }))).toHaveLength(compared(all()).length + 1);
  expect(compared(all({ lost: 1 }))).toHaveLength(compared(all()).length + 1);
});

test("every file says what it is and why it has no lines", () => {
  expect(kind(file({ kind: "untracked", path: "x/logo.PNG", binary: true }))).toBe("New picture, not in Git yet");
  expect(kind(file({ binary: true }))).toBe("Changed binary file");
  expect(kind(file({ kind: "renamed" }))).toBe("Renamed");
  const none = { plus: 0, minus: 0 };
  expect(remarks(file({ kind: "new", ...none }))).toEqual(["The file is empty."]);
  expect(remarks(file({ kind: "renamed", ...none }))).toEqual(["Only the name changed."]);
  expect(remarks(file({ runs: true, ...none }))).toEqual(["It can now be run as a program."]);
  expect(remarks(file({ patch: "@@" }))).toEqual([]);
  expect(remarks(file({ patch: "@@", cut: true, mixed: true }))).toHaveLength(2);
  for (const odd of [{ large: true, binary: true }, { filtered: true }, { cut: true }, { binary: true }, { kind: "project" }, { kind: "undone" }] as const) {
    expect(remarks(file({ ...none, ...odd })), JSON.stringify(odd)).toHaveLength(1);
  }
});

test("a reason from a newer server is still a sentence", () => {
  expect(why("ssh")).toMatch(/SSH/);
  expect(why("something new")).toMatch(/could not/i);
});

// From an independent review. Fails on 70f4e47.
test("letters that look like nothing are shown, also those that count as letters in code", () => {
  for (const letter of ["\u3164", "\u00ad", "\u115f", "\u{e0061}"]) expect(visible(`a${letter}b`)).not.toBe(`a${letter}b`);
});
