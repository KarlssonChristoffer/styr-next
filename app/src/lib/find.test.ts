import { expect, test } from "vitest";
import { around, Finder, fold, long, places, prose, type Row } from "./find";
import type { Item } from "./types";

const base = { ts: 0, uuid: "u", images: [], status: "read" };
const row = (id: number, rest: object): Row => ({ key: id, item: { id, ...base, ...rest } as unknown as Exclude<Item, { kind: "tool" }> });
const tool = (id: number, rest: object) => ({ id, ts: 0, kind: "tool", tool_id: "t" + id, name: "Bash", input: {}, output: "", status: "ok", ended: 1, inside: null, steps: 0, images: [], ...rest }) as any;
function find(rows: Row[], words: string, finder = new Finder(), told = new Set<number>()) {
  const work = finder.look(rows, fold(words), "/proj", told);
  for (;;) {
    const step = work.next();
    if (step.done) return step.value.map((h) => [h.id, h.n]);
  }
}

test("a reply is searched as it is shown, without its marks", () => {
  const text = "# Title\n\nThe **Pay** button, see `a*b` and [the page](http://hidden.example).\nNext &amp; last\n\n- one\n- [x] *two*\n\n> quoted\n\n|a|b|\n|-|-|\n|1|`2`|\n\n```ts\nif (a < b) {}\n```";
  expect(prose(text)).toBe("Title\nThe Pay button, see a*b and the page.\nNext & last\none\ntwo\nquoted\na\nb\n1\n2\nif (a < b) {}");
});

test("tags the window removes are not found, but their text is", () => {
  expect(prose("A <b>bold</b> <!-- secret --> word")).toBe("A bold  word");
  expect(prose("<div>one<script>secret</script></div><div>two</div>").split("\n").filter(Boolean)).toEqual(["one", "two"]);
});

test("case and Å, Ä and Ö work as in the list search, and positions hold for letters that grow", () => {
  expect(fold("ÅÄÖ\u00a0É")).toBe("åäö é");
  expect(places(fold("Åka och åka, aka"), fold("ÅKA"))).toEqual([0, 8]);
  // "İ" becomes two characters in lower case.
  expect(fold("İİ Pay")).toHaveLength(6);
  expect(places(fold("İİ Pay"), "pay")).toEqual([3]);
  expect(places("aaaa", "aa")).toEqual([0, 2]);
  expect(places("aaaa", "")).toEqual([]);
});

test("what folds away is searched too, and a command counts once", () => {
  const rows: Row[] = [
    row(1, { kind: "user", text: "run lantern" }),
    { key: 2, tools: [
      tool(2, { input: { command: "cat lantern.txt" }, output: "LANTERN\nlantern on" }),
      tool(3, { input: { command: "npm test", description: "Test the lantern" }, output: "ok" }),
      tool(4, { name: "Edit", input: { file_path: "/proj/src/lantern.ts", old_string: "a\nlantern", new_string: "a\nharbour" } }),
      tool(5, { name: "Read", input: { file_path: "/proj/lantern.ts" }, output: "x" }),
      tool(6, { status: "stopped", output: "lantern stopped" }),
    ] },
  ];
  expect(find(rows, "Lantern")).toEqual([[1, 1], [2, 3], [3, 1], [4, 2], [5, 1]]);
  expect(find(rows, "+ harbour")).toEqual([[4, 1]]);
  expect(find(rows, "/proj/")).toEqual([]);
});

test("questions, plans, notes and errors are searched as they are shown", () => {
  const ask = { kind: "ask", request: "r", tool_id: null, rules: [], reason: null, status: "answered" };
  const rows = [
    row(1, { ...ask, what: "question", tool: "Q", input: { questions: [{ question: "Which harbour?" }] }, answer: { choice: "allow", message: null, answers: { "Which harbour?": "The harbour in the north" } } }),
    row(2, { ...ask, what: "plan", tool: "P", status: "allowed", input: { plan: "Go to the **har**bour" }, answer: { choice: "allow", message: null, answers: null } }),
    row(3, { ...ask, what: "permission", tool: "Bash", status: "denied", input: { command: "rm harbour" }, answer: { choice: "deny", message: "Leave the harbour", answers: null } }),
    row(4, { kind: "note", text: "Harbour noted" }),
    row(5, { kind: "turn", ms: 1, result: "failed", error: "harbour broke" }),
    row(6, { kind: "turn", ms: 1, result: "done", error: null }),
  ];
  expect(find(rows, "harbour")).toEqual([[1, 2], [2, 1], [3, 2], [4, 1], [5, 1]]);
  // The tool row tells what was denied, so the answer stands without it.
  expect(find(rows.slice(2, 3), "harbour", new Finder(), new Set([3]))).toEqual([[3, 1]]);
});

test("only a message that changed is read again", () => {
  const text = { id: 2, ts: 0, kind: "text", text: "one lantern", done: false } as any;
  const old = { id: 1, ...base, kind: "user", get text() { reads++; return "a lantern"; } } as any;
  let reads = 0;
  const rows: Row[] = [{ key: 1, item: old }, { key: 2, item: text }];
  const finder = new Finder();
  expect(find(rows, "lantern", finder)).toEqual([[1, 1], [2, 1]]);
  text.text += " and a lantern";
  expect(find(rows, "lantern", finder)).toEqual([[1, 1], [2, 2]]);
  expect(finder.read).toBe(3);
  expect(find(rows, "and", finder)).toEqual([[2, 1]]);
  expect(finder.read).toBe(3);
});

test("a reply that cannot have the words is not taken apart, and no match is missed", () => {
  const texts = ["plain words", "gir**affe**", "`gir`affe", "[gir](http://x)affe", "gir[affe](http://x)", "[gir](http://x)[affe](http://y)", "gir<b>affe</b>", "&#103;iraffe", "see [the giraffe](http://x) here", "http and giraf fe", "gir\\affe"];
  const rows = texts.map((text, i) => row(i, { kind: "text", text, done: true }));
  const right = texts.flatMap((t, i) => (places(fold(prose(t)), "giraffe").length ? [[i, 1]] : []));
  expect(right).toHaveLength(8);
  const finder = new Finder();
  expect(find(rows, "giraffe", finder)).toEqual(right);
  expect(finder.read).toBeLessThan(texts.length);
  expect(find(rows, "=>")).toEqual([]);
});

test("the nearest match comes first, onwards and then back", () => {
  const rows = ["a lantern", "nothing", "a lantern", "here", "nothing", "a lantern", "a lantern"].map((text, i) => row(i, { kind: "user", text }));
  const order = (start: number) => [...new Finder().look(rows, "lantern", "", new Set(), start)].flatMap((h) => (h ? [h.id] : []));
  expect(order(3)).toEqual([5, 6, 2, 0]);
  expect(find(rows, "lantern").map(([id]) => id)).toEqual([0, 2, 5, 6]);
});

test("the line around a match is short enough to be read out", () => {
  expect(around("first\nthe match here\nlast", 10)).toBe("the match here");
  const long = around("x".repeat(500) + " match " + "y".repeat(500), 501);
  expect(long).toContain("match");
  expect(long.length).toBeLessThan(130);
});

test("a letter stored as two characters is the same letter", () => {
  const two = fold("Blått".normalize("NFD") + " och blått");
  expect(places(two, "blått")).toEqual([0, 11]);
  expect(places(two, "blått".normalize("NFD"))).toEqual([0, 11]);
  expect([long(two, 0, "blått"), long(two, 11, "blått")]).toEqual([6, 5]);
});

// Found in review. Each one fails until it is fixed.
test.each([
  ["a letter by its name", "Bl&aring; &ouml;l &mdash; klart", "Blå öl — klart"],
  ["a line break in a cell", "|a|\n|-|\n|ett<br>rad|", "a\nett\nrad"],
  ["a script in a line", "a <script>secret</script> b", "a  b"],
])("red: %s is searched as it is shown", (_, text, shown) => {
  expect(prose(text)).toBe(shown);
});
