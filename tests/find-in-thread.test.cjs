// Finds words in an open thread as a user does, in the built window against a private loopback styrd and fake_claude.
// Scratch data only. Needs `cargo build -p styrd`, the built app, Node 22.13 or later (node:sqlite) and playwright-core on
// NODE_PATH. Leave ENGINE unset for all three browsers or choose chrome, webkit or firefox. Give a case's name to run only
// that. SHOTS is a file prefix for screenshots.
//
// The last case times the search in 10,000 messages while an agent writes, and fails above LIMITS.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { DatabaseSync } = require("node:sqlite");
const { setTimeout: sleep } = require("node:timers/promises");

const engines = { chrome: chromium, webkit, firefox };
const chosen = process.env.ENGINE === undefined ? Object.keys(engines) : [process.env.ENGINE];
if (chosen.some(name => !engines[name]) || process.argv.length > 3) {
  console.error("Usage: node tests/find-in-thread.test.cjs [case]\nENGINE must be chrome, webkit or firefox when set.");
  process.exit(2);
}
const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const dist = path.resolve(process.env.APP_DIST || "app/dist");
const MESSAGES = 10_000;
/** Milliseconds. A few times the slowest seen, so a slow computer passes and a search that holds up the window does not. */
const LIMITS = { firstCount: 4000, step: 1500, pause: 200 };
let windowOrigin;

async function until(what, get, ok = Boolean, ms = 9000) {
  let got;
  for (const end = Date.now() + ms; Date.now() < end; await sleep(25)) if (ok(got = await get())) return got;
  throw Error(`Timed out: ${what}. Last: ${JSON.stringify(got)?.slice(0, 200)}`);
}

// ---- What the threads hold ----

const user = text => ({ kind: "user", uuid: crypto.randomUUID(), text, images: [], status: "read" });
const reply = text => ({ kind: "text", text, done: true });
let tools = 0;
const tool = (name, input, output, more) => ({ kind: "tool", tool_id: "t" + ++tools, name, input, output, status: "ok", ended: 2, inside: null, steps: 0, images: [], ...more });
const ask = (what, input, answer, status = "allowed") => ({ kind: "ask", request: "r" + ++tools, tool_id: null, what, tool: "X", input, rules: [], reason: null, status, answer });
const done = { kind: "turn", ms: 2000, result: "done", error: null };
const filler = n => Array.from({ length: n }, (_, i) => i % 2 ? reply(`Reply ${i} about nothing much.\n\nWith a second paragraph.`) : user(`Message ${i} about nothing much.`));
const long = word => Array.from({ length: 60 }, (_, i) => i === 45 ? `line with ${word}` : `line ${i}`).join("\n");

/** As much as an ordinary reply. */
const body = "\n\nThis part has **some** words with `code` in them and [a link](https://part.example/page) too.".repeat(6);

const seeds = {
  big: Array.from({ length: MESSAGES }, (_, n) => n === 0 ? user("Start here: zebrafirst") : n === 4001 ? reply("The **zebra** middle is `quagga` land") :
    n % 2 ? reply(`Reply ${n}: the **lantern** is checked, see \`src/part-${n % 97}.ts\`.\n\n- one thing changed\n- the tests pass${body}`) : user(`Message ${n}: please check the lantern.`)),
  steps: [...filler(30), user("first giraffe"), ...filler(30), reply("a Giraffe and a **gir**affe"), ...filler(30), reply("last [giraffe](http://giraffe.example)"), ...filler(30)],
  folded: [...filler(20),
    tool("Bash", { command: "cat okapi.txt" }, "nothing"), tool("Bash", { command: "ls", description: "List it" }, long("tapir")), tool("Read", { file_path: "C:\\proj\\a.ts" }, "x"), reply("After the steps."),
    ...filler(10), tool("Edit", { file_path: "C:\\proj\\b.ts", old_string: "a", new_string: "a\nconst tapir = 1;" }, "ok"), reply("Edited."),
    ...filler(10), user(long("tapir")), ...filler(10), ask("plan", { plan: long("tapir").replaceAll("\n", "\n\n") }, { choice: "allow", message: null, answers: null }), ...filler(10),
    { kind: "turn", ms: 5, result: "failed", error: "API Error: 529 tapir" }, { kind: "note", text: "note ".repeat(300) + "tapir" }, ...filler(20)],
  letters: [user("ÅNGSTRÖM på ön"), reply("Vi mäter i **ångs**tröm."), done, ...filler(4)],
  withdrawn: filler(400),
};

function seed(home) {
  const db = new DatabaseSync(path.join(home, "styr.db"));
  const threads = db.prepare("INSERT INTO threads (id, data) VALUES (?, ?)"), items = db.prepare("INSERT INTO items (thread, data) VALUES (?, ?)");
  db.exec("BEGIN");
  for (const [id, list] of Object.entries(seeds)) {
    threads.run(id, JSON.stringify({ id, title: "Thread " + id, cwd: home, copy: false, model: null, mode: null, model_now: null, mode_now: null, session: null,
      state: "idle", activity: null, created: 1, updated: 1, archived: false, unread: false, branch: null, pr: null }));
    list.forEach((item, n) => items.run(id, JSON.stringify({ id: 0, ts: n + 1, ...item })));
  }
  db.exec("COMMIT");
  db.close();
}

// ---- One window ----

async function open(browser, server, id, { width = 1100, height = 720, scale = 1 } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, deviceScaleFactor: scale });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const t = { page, context, id, acts: [], errors: [], api: server.api };
  // Firefox reports one from its own empty page, before the window has loaded.
  page.on("pageerror", e => page.url() === "about:blank" || t.errors.push(e.message));
  page.on("request", r => {
    const what = r.method() !== "GET" && new URL(r.url()).pathname.match(/\/(stop|answer|send|withdraw)$/)?.[1];
    if (what) t.acts.push(what);
  });
  await page.addInitScript(id => { localStorage.open = id; }, id);
  await page.goto(`${windowOrigin}/#port=${server.port}&token=${server.token}`);
  t.box = page.locator("main .composer textarea");
  t.view = page.locator("main .view");
  t.dialog = page.getByRole("dialog", { name: "Find in thread" });
  t.field = t.dialog.getByRole("textbox", { name: "Find in thread" });
  t.count = () => t.dialog.locator("[data-count]").innerText();
  t.counts = text => until(`count ${text}`, t.count, got => got === text);
  t.told = () => t.dialog.getByRole("status").innerText();
  t.settle = () => page.evaluate(() => new Promise(ok => requestAnimationFrame(() => requestAnimationFrame(ok))));
  t.top = () => t.view.evaluate(v => v.scrollTop);
  t.focus = () => page.evaluate(() => document.activeElement.getAttribute("aria-label") ?? document.activeElement.tagName);
  t.rows = () => page.locator("main .view .row").count();
  t.find = async words => { await page.keyboard.press("Control+f"); await t.field.fill(words); };
  /** The marked match: its words, the row it is in, and whether all of it can be seen. */
  t.here = () => page.evaluate(() => {
    const [range] = CSS.highlights.get("here") ?? [];
    if (!range?.startContainer.isConnected) return null;
    const box = range.getBoundingClientRect(), x = box.x + box.width / 2, y = box.y + box.height / 2;
    const seen = document.elementFromPoint(x, y);
    return { text: range.toString(), row: range.startContainer.parentElement.closest(".row")?.innerText.slice(0, 60), y: Math.round(box.y),
      seen: box.height > 0 && !!seen?.closest(".view") && range.commonAncestorContainer.parentElement.closest(".row").contains(seen) };
  });
  t.lands = async (text, row) => {
    const here = await until(`${text} is in sight`, t.here, h => h?.seen && h.text.toLowerCase() === text.toLowerCase() && (!row || h.row.includes(row)));
    await t.settle();
    return here;
  };
  await until("the thread shows", () => page.locator("main .view .row").count());
  await until("ready", () => page.locator("main .talk:not([inert])").count());
  await t.settle();
  return t;
}

// ---- Cases ----

const cases = {
  "a match far back is found, and Escape returns to the same place": ["big", async t => {
    await t.box.fill("my draft");
    await t.box.evaluate(el => el.setSelectionRange(2, 4));
    await t.view.evaluate(v => { v.scrollTop -= 700; });
    await t.settle();
    const before = [await t.top(), await t.rows()];
    await t.find("zebrafirst");
    await t.counts("1 of 1");
    await t.lands("zebrafirst", "Start here");
    assert(await t.rows() < 400, "only a part of the thread is drawn: " + await t.rows());
    assert.equal(await t.focus(), "Find in thread");
    await t.page.keyboard.press("Escape");
    await t.settle();
    assert.equal(await t.dialog.count(), 0);
    assert.deepEqual([await t.top(), await t.rows()], before);
    assert.equal(await t.focus(), "Message");
    assert.deepEqual(await t.box.evaluate(el => [el.value, el.selectionStart, el.selectionEnd]), ["my draft", 2, 4]);
    assert.equal(await t.page.evaluate(() => CSS.highlights.size), 0);
    assert.deepEqual(t.acts, []);
  }],
  "Enter, Shift+Enter, F3 and the buttons step through every match": ["steps", async t => {
    await t.find("GIRAFFE");
    await t.counts("4 of 4");
    assert.equal((await t.lands("giraffe", "last")).text, "giraffe");
    await t.page.keyboard.press("Enter");
    await t.counts("1 of 4");
    await t.lands("giraffe", "first");
    await t.shot("steps");
    await t.page.keyboard.press("F3");
    await t.counts("2 of 4");
    assert.equal((await t.lands("giraffe", "a Giraffe")).text, "Giraffe");
    await t.dialog.getByRole("button", { name: "Next match" }).click();
    await t.counts("3 of 4");
    // The letters are on both sides of a mark for bold.
    await until("across bold", t.here, h => h?.text === "giraffe");
    await t.page.keyboard.press("Shift+F3");
    await t.counts("2 of 4");
    await t.page.keyboard.press("Shift+Enter");
    await t.dialog.getByRole("button", { name: "Previous match" }).click();
    await t.counts("4 of 4");
    await t.field.fill("no such words");
    await t.counts("No matches");
    assert.equal(await t.here(), null);
    await t.field.fill("");
    await t.counts("");
  }],
  "marking changes no element on the page": ["steps", async t => {
    const page = () => t.view.evaluate(v => v.querySelector(".inner").innerHTML);
    const before = await page();
    await t.find("nothing much");
    await t.lands("nothing much");
    assert(await t.page.evaluate(() => CSS.highlights.get("found").size) > 2);
    assert.equal(await page(), before);
  }],
  "matches in folded groups open them, and they fold again": ["folded", async t => {
    const opened = () => t.page.locator("main .view [aria-expanded=true]").count();
    await t.find("tapir");
    await t.counts("6 of 6");
    await t.lands("tapir", "note");
    const at = async (n, row, open) => {
      await t.counts(`${n} of 6`);
      await t.lands("tapir", row);
      assert.equal(await opened(), open, "opened at " + n);
    };
    await t.page.keyboard.press("Enter");
    // The group and the command in it.
    await at(1, "", 2);
    await t.page.keyboard.press("Enter");
    await t.shot("folded");
    await at(2, "Edited b.ts", 1);
    await t.shot("edited");
    await t.page.keyboard.press("Enter");
    await at(3, "line 0", 0);
    await t.page.getByRole("button", { name: "Show less" }).waitFor();
    await t.page.keyboard.press("Enter");
    await at(4, "plan", 1);
    assert.equal(await t.page.getByRole("button", { name: "Show less" }).count(), 0);
    await t.page.keyboard.press("Enter");
    await at(5, "Claude is overloaded", 0);
    await t.field.fill("cat okapi");
    await t.counts("1 of 1");
    await t.lands("cat okapi");
    assert.equal(await opened(), 2);
    // The user can still fold what the search opened.
    await t.page.locator("main .view .sum[aria-expanded=true]").click();
    assert.equal(await opened(), 0);
    await t.page.keyboard.press("F3");
    await t.lands("cat okapi");
    await t.field.focus();
    await t.page.keyboard.press("Escape");
    await until("all folded", opened, n => n === 0);
  }],
  "Å, Ä and Ö in either case, and across bold": ["letters", async t => {
    await t.find("Ångström");
    await t.counts("1 of 2");
    assert.equal((await t.lands("ångström")).text, "ÅNGSTRÖM");
    await t.page.keyboard.press("Enter");
    await t.counts("2 of 2");
    assert.equal((await t.lands("ångström")).text, "ångström");
    // Only the start of a word, and no page address or mark.
    await t.field.fill("angstrom");
    await t.counts("No matches");
    await t.field.fill("**");
    await t.counts("No matches");
  }],
  "a thread opened from the list search lands on the match": ["letters", async t => {
    const search = t.page.locator("nav .search input");
    const goes = async (words, thread, row) => {
      await search.fill(words);
      await t.page.locator("nav .thread").filter({ hasText: "Thread " + thread }).click();
      await until("the match is in sight", () => t.page.evaluate(() => {
        const [hit] = CSS.highlights.get("hit") ?? [];
        const box = hit?.startContainer.isConnected && hit.getBoundingClientRect(), view = document.querySelector("main .view").getBoundingClientRect();
        return box && box.height > 0 && box.top >= view.top && box.bottom <= view.bottom && hit.startContainer.parentElement.closest(".row").innerText;
      }), text => text && text.includes(row));
    };
    await goes("zebrafirst", "big", "Start here");
    assert(await t.rows() < 400, "only a part of the thread is drawn: " + await t.rows());
    // The rest of the thread is still within reach.
    await t.view.evaluate(v => { v.scrollTop = v.scrollHeight; });
    const rows = await t.rows();
    await t.page.getByRole("button", { name: "Show later messages" }).click();
    await until("later messages", t.rows, n => n > rows);
    await t.page.getByRole("button", { name: "Jump to bottom" }).click();
    await t.page.locator("main .view .row").filter({ hasText: `Reply ${MESSAGES - 1}:` }).waitFor();
    await until("the end", () => t.view.evaluate(v => v.scrollHeight - v.scrollTop - v.clientHeight), n => n < 2);
    // Inside a long message that is cut short.
    await goes("line with tapir", "folded", "line with tapir");
  }],
  "leaving the thread keeps the place, and the box closes": ["steps", async t => {
    await t.find("first giraffe");
    const { y } = await t.lands("first giraffe");
    await t.page.locator("nav .thread").filter({ hasText: "Thread letters" }).click();
    await t.page.getByText("ÅNGSTRÖM på ön").waitFor();
    assert.equal(await t.dialog.count(), 0);
    await t.page.locator("nav .thread").filter({ hasText: "Thread steps" }).click();
    const row = t.page.locator("main .view .row").filter({ hasText: "first giraffe" });
    await row.waitFor();
    await t.settle();
    assert(Math.abs((await row.locator("p").boundingBox()).y - y) < 60, "the row is where it was");
    // The same in an early part of a long thread, which is still not drawn whole.
    await t.page.locator("nav .thread").filter({ hasText: "Thread big" }).click();
    await t.page.locator("main .view .row").filter({ hasText: `Reply ${MESSAGES - 1}:` }).waitFor();
    await t.find("zebrafirst");
    await t.lands("zebrafirst");
    await t.page.locator("nav .thread").filter({ hasText: "Thread letters" }).click();
    await t.page.getByText("ÅNGSTRÖM på ön").waitFor();
    await t.page.locator("nav .thread").filter({ hasText: "Thread big" }).click();
    await until("the first message", () => t.page.getByText("zebrafirst").evaluate(el => el.getBoundingClientRect().bottom > el.closest(".view").getBoundingClientRect().top));
    assert(await t.rows() < 400);
  }],
  "Close stays at the match": ["big", async t => {
    await t.find("quagga");
    await t.counts("1 of 1");
    const { y } = await t.lands("quagga");
    await t.dialog.getByRole("button", { name: "Close" }).click();
    await t.settle();
    const box = await t.page.locator("main .view code", { hasText: "quagga" }).boundingBox();
    assert(Math.abs(box.y - y) < 8, `the words stay still: ${y} to ${box.y}`);
    assert.equal(await t.focus(), "Message");
    // The words are kept for the next time.
    await t.page.keyboard.press("F3");
    assert.equal(await t.field.inputValue(), "quagga");
  }],
  "nothing in the find box answers a permission or stops the agent": ["ask", async t => {
    await t.page.locator("main .ask").waitFor();
    // Clicks and answers count only once the request has been on the screen for a moment.
    await sleep(500);
    await t.page.keyboard.press("Control+f");
    const open = async () => (await t.api("threads/" + t.id)).items.filter(i => i.kind === "ask" && i.status === "open").length;
    for (const key of ["1", "Enter", "2", "Enter", "Enter", "3", "Enter", "ArrowDown", "Enter", " ", "Enter"]) await t.page.keyboard.press(key);
    assert.equal(await t.field.inputValue(), "123 ");
    await t.field.fill("lov");
    await t.counts("1 of 1");
    for (const name of ["Previous match", "Next match", "Close"]) {
      const button = t.dialog.getByRole("button", { name });
      await button.focus();
      for (const key of ["1", "2", "a"]) await t.page.keyboard.press(key);
      assert.equal(await t.page.locator("main .ask button.at, main .ask button.mark").count(), 0);
      if (name !== "Close") await t.page.keyboard.press("Enter");
      assert.equal(await t.dialog.count(), 1);
    }
    assert.equal(await t.box.inputValue(), "");
    await t.field.focus();
    // A held Escape closes the box and nothing more.
    for (let i = 0; i < 4; i++) await t.page.keyboard.down("Escape");
    await t.page.keyboard.up("Escape");
    await sleep(300);
    assert.equal(await t.dialog.count(), 0);
    assert.deepEqual(t.acts, []);
    assert.equal(await open(), 1);
    // Clicking in the thread leaves the box open. Escape there is still about the box.
    await t.find("lov");
    await t.counts("1 of 1");
    await t.page.locator("main .view .row").first().click({ position: { x: 2, y: 2 } });
    await t.page.keyboard.press("Escape");
    assert.equal(await t.dialog.count(), 0);
    await sleep(200);
    assert.deepEqual(t.acts, []);
    // The next one has its ordinary meaning, and so has one in the message box.
    await t.page.keyboard.press("Control+f");
    await t.box.focus();
    await t.page.keyboard.press("Escape");
    await until("the agent is stopped", () => t.acts.join(), got => got === "stop");
  }],
  "other keys keep their meaning in the find box": ["letters", async t => {
    await t.find("ön");
    await t.counts("1 of 1");
    await t.page.keyboard.press("Control+k");
    assert.equal(await t.focus(), "Search threads");
    await t.page.keyboard.press("Control+f");
    assert.equal(await t.focus(), "Find in thread");
    assert.equal(await t.page.evaluate(() => getSelection().toString() || document.activeElement.value.slice(document.activeElement.selectionStart, document.activeElement.selectionEnd)), "ön");
    await t.page.keyboard.press("Control+n");
    await t.page.getByRole("button", { name: "Choose folder" }).waitFor();
    assert.equal(await t.dialog.count(), 0);
  }],
  "new text moves neither the reader nor the match": ["write", async t => {
    const size = () => t.page.locator("main .view .answer").last().innerText().then(s => s.length);
    await t.box.fill("lång okapi");
    await until("can send", () => t.page.locator("main .composer .send").isEnabled());
    await t.box.press("Enter");
    await until("it writes", () => t.page.locator("main .view .writing").count());
    await until("some text", size, n => n > 150);
    // At the end, with the box open and nothing to look for yet.
    await t.page.keyboard.press("Control+f");
    await t.settle();
    let [top, length] = [await t.top(), await size()];
    await until("more text", size, n => n > length + 150);
    assert.equal(await t.top(), top);
    await t.field.fill("okapi");
    const { y } = await t.lands("okapi");
    const [n] = (await t.count()).split(" of ");
    length = await size();
    await until("more text", size, n => n > length + 200);
    const after = await t.here();
    assert.equal(after.y, y);
    assert.equal((await t.count()).split(" of ")[0], n);
    // What it wrote meanwhile is found as well.
    const word = "stycke";
    await t.field.fill(word);
    const total = async () => Number((await t.count()).split(" of ")[1] ?? 0);
    const first = await until("matches", total);
    await until("new matches", total, now => now > first);
    await t.page.keyboard.press("Escape");
    // Back to following the end.
    await until("the end", () => t.view.evaluate(v => v.scrollHeight - v.scrollTop - v.clientHeight), n => n < 2);
    length = await size();
    await until("more text", size, n => n > length + 100);
    await t.settle();
    assert(await t.view.evaluate(v => v.scrollHeight - v.scrollTop - v.clientHeight) < 48);
    // Sending goes to the end and follows. The next step reads in peace again.
    await t.page.keyboard.press("Control+f");
    await t.box.fill("okapi again");
    await t.box.press("Enter");
    await t.page.locator("main .view .mine p", { hasText: "okapi again" }).waitFor();
    await t.field.fill("okapi");
    await t.counts("2 of 2");
    await t.page.keyboard.press("Enter");
    await t.counts("1 of 2");
    const still = await t.lands("okapi");
    await sleep(700);
    assert.equal((await t.here()).y, still.y);
    assert.deepEqual(t.acts, ["send", "send"]);
  }],
  "a screen reader is told the place and the line": ["steps", async t => {
    await t.find("giraffe");
    await t.counts("4 of 4");
    await until("told", t.told, s => s === "Match 4 of 4. Agent: last giraffe");
    await t.page.keyboard.press("Enter");
    await until("told", t.told, s => s === "Match 1 of 4. You: first giraffe");
    await t.field.fill("no such words");
    await until("told", t.told, s => s === "No matches");
    // With the keyboard only: from the field through the buttons and back.
    const names = [];
    await t.field.fill("giraffe");
    await t.field.focus();
    for (let i = 0; i < 3; i++) { await t.page.keyboard.press("Tab"); names.push(await t.focus()); }
    assert.deepEqual(names, ["Previous match", "Next match", "Close and stay here"]);
  }],
};

Object.assign(cases, {
  // Faults found in review. Each one fails until it is fixed.
  "red: a new reply is not marked as read while an old part of the thread is shown": ["big", async t => {
    const unread = async () => (await t.api("state")).threads.find(x => x.id === t.id).unread;
    const open = async (id, row) => { await t.page.locator("nav .thread").filter({ hasText: "Thread " + id }).click(); await t.view.getByText(row).first().waitFor(); };
    await t.find("quagga");
    await t.lands("quagga");
    await t.dialog.getByRole("button", { name: "Close" }).click();
    await t.api(`threads/${t.id}/send`, { text: "hejsan", images: [], uuid: crypto.randomUUID() });
    await until("the reply is unread", unread);
    await open("letters", "ÅNGSTRÖM på ön");
    await t.page.locator("nav .thread").filter({ hasText: "Thread big" }).click();
    await t.view.locator(".row").first().waitFor();
    await sleep(700);
    const shown = await t.view.getByText("Du skrev: hejsan").count();
    assert(shown || await unread(), "the reply is neither on the screen nor unread");
    // Whichever it opens at, more messages below must not move what is read.
    const later = t.page.getByRole("button", { name: "Show later messages" });
    if (!await later.count()) return;
    const top = await t.top();
    await later.evaluate(b => b.click());
    await sleep(300);
    assert.equal(await t.top(), top);
  }],
  ...Object.fromEntries([true, false].map(find => [`${find ? "red: Escape from the find box" : "control: staying on the button"} does not count as choosing Interrupt and send after a decision`, ["write", async t => {
    const send = text => t.api(`threads/${t.id}/send`, { text, images: [], uuid: crypto.randomUUID() });
    await send("shared tool: +echo hi;@decide;?echo hi");
    await until("it works", async () => (await t.api("threads/" + t.id)).items.some(i => i.kind === "tool"));
    await send("Alpha");
    const button = t.page.getByRole("button", { name: "Interrupt and send" });
    await button.waitFor();
    await button.focus();
    if (find) await t.find("alpha");
    fs.writeFileSync(path.join(t.cwd, "decide"), "");
    await t.page.locator("main .ask").waitFor();
    await sleep(500);
    if (find) await t.page.keyboard.press("Escape");
    await sleep(500);
    await t.page.keyboard.press("Enter");
    await sleep(300);
    assert.deepEqual(t.acts, []);
  }]])),
  ...Object.fromEntries([
    ["red: Enter held on Close does not go on to stop the agent", async t => {
      await t.dialog.getByRole("button", { name: "Close" }).focus();
      for (let i = 0; i < 4; i++) await t.page.keyboard.down("Enter");
      await t.page.keyboard.up("Enter");
    }],
    ["red: a quick second Escape does not stop the agent", async t => {
      for (let i = 0; i < 2; i++) await t.page.keyboard.press("Escape");
    }],
  ].map(([name, act]) => [name, ["write", async t => {
    await t.api(`threads/${t.id}/send`, { text: "långsamt", images: [], uuid: crypto.randomUUID() });
    const stop = t.page.getByRole("button", { name: "Stop agent" });
    await stop.waitFor();
    await stop.focus();
    await t.find("hej");
    await act(t);
    await sleep(300);
    assert.equal(await t.dialog.count(), 0);
    assert.deepEqual(t.acts, []);
  }]])),
  "red: after Jump to bottom and Escape, new text does not pull the reader away": ["steps", async t => {
    await t.view.evaluate(v => { v.scrollTop -= 1500; });
    await t.settle();
    const top = await t.top();
    await t.find("first giraffe");
    await t.lands("first giraffe");
    await t.page.getByRole("button", { name: "Jump to bottom" }).click();
    await until("the end", () => t.view.evaluate(v => v.scrollHeight - v.scrollTop - v.clientHeight), n => n < 2);
    await t.field.press("Escape");
    await sleep(300);
    assert.equal(await t.top(), top, "Escape returns to the place");
    await t.api(`threads/${t.id}/send`, { text: "hejsan", images: [], uuid: crypto.randomUUID() });
    await sleep(700);
    assert.equal(await t.top(), top, "and it stays there");
  }],
});

/** Everything the window asks of the server that acts on the agent, with what it said. */
function heard(t) {
  const all = [];
  t.page.on("request", r => {
    const what = r.method() === "PATCH" ? "change" : /\/(answer|stop|send)$/.exec(new URL(r.url()).pathname)?.[1];
    // That a reply was seen is not something the user did.
    if (what && r.postData() !== '{"seen":true}') all.push(`${what} ${r.postData()}`);
  });
  return all;
}
const button = (t, name) => t.page.getByRole("button", { name });
const close = t => t.dialog.getByRole("button", { name: "Close" });
/** Puts focus on the button that allows a command, or on the one that stops a working agent. */
async function dangerous(t, kind) {
  if (kind === "write") await t.api(`threads/${t.id}/send`, { text: "långsamt", images: [], uuid: crypto.randomUUID() });
  const at = button(t, kind === "write" ? "Stop agent" : "Allow once");
  await at.waitFor();
  // A question takes no key just after it comes.
  await sleep(600);
  await at.focus();
}
// Keys and clicks meant for the box, where focus was on something that acts.
for (const [kind, what] of [["ask", "allow a command"], ["write", "stop the agent"]]) {
  cases[`Space twice on Close does not ${what}`] = [kind, async t => {
    const acts = heard(t);
    await dangerous(t, kind);
    await t.find("lov");
    await close(t).focus();
    for (let i = 0; i < 2; i++) { await t.page.keyboard.press("Space"); await sleep(120); }
    await sleep(200);
    assert.equal(await t.dialog.count(), 0);
    assert.deepEqual(acts, []);
  }];
  for (const way of ["the mouse", "Ctrl+F and Escape"]) cases[`focus moved to the message box stays there after ${way}, and Enter does not ${what}`] = [kind, async t => {
    const acts = heard(t);
    await dangerous(t, kind);
    await t.find("lov");
    await t.box.click();
    await t.page.keyboard.type("No, not that");
    if (way === "the mouse") await close(t).click();
    else { await t.page.keyboard.press("Control+f"); await sleep(100); await t.page.keyboard.press("Escape"); }
    assert(await t.box.evaluate(el => el === document.activeElement), "focus is in the message box");
    // A space is part of the text even just after the box closed.
    await t.page.keyboard.type(" ok");
    assert.equal(await t.box.inputValue(), "No, not that ok");
    await sleep(700);
    await t.page.keyboard.press("Enter");
    await sleep(400);
    assert(acts.length && !acts.some(a => a.startsWith("stop") || a.includes('"allow"')), acts.join());
  }];
}
for (const where of ["find", "message"]) cases[`Escape while composing a letter in the ${where} box does not stop the agent`] = ["write", async t => {
  // Only Chrome's own protocol can compose. Elsewhere the event is made by hand.
  const acts = heard(t);
  await dangerous(t, "write");
  if (where === "find") await t.find("hej");
  else await t.box.focus();
  const cdp = await t.context.newCDPSession(t.page).catch(() => null);
  if (cdp) {
    await cdp.send("Input.imeSetComposition", { text: "に", selectionStart: 1, selectionEnd: 1 });
    await t.page.keyboard.press("Escape");
  } else await t.page.evaluate(() => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true, cancelable: true })));
  await sleep(300);
  assert.deepEqual(acts, []);
}];
for (const [width, height] of [[380, 240], [640, 400], [1100, 720]]) cases[`a double click on Close reaches nothing behind it: ${width}x${height}`] = ["steps", async t => {
  const acts = heard(t);
  await t.find("giraffe");
  await t.counts("4 of 4");
  const b = await close(t).boundingBox();
  const at = [b.x + b.width / 2, b.y + b.height / 2];
  await t.page.mouse.click(...at, { clickCount: 2, delay: 40 });
  await sleep(300);
  assert.equal(await t.dialog.count(), 0);
  assert.deepEqual(acts, []);
  // The next click there counts again.
  await sleep(600);
  const again = t.page.evaluate(() => new Promise(ok => { addEventListener("click", () => ok(true), { once: true }); setTimeout(() => ok(false), 1000); }));
  await t.page.mouse.move(at[0] - 60, at[1]);
  await t.page.mouse.click(at[0] - 300, at[1]);
  assert(await again, "a later click is not held back");
}, { width, height }];
for (const [way, key] of [["Escape", "Enter"], ["the mouse", "Enter"], ["the mouse", "Space"], ["Ctrl+F again and Escape", "Enter"]]) cases[`Interrupt and send reached from the box still asks after a new decision: ${way}, ${key}`] = ["write", async t => {
  const acts = heard(t);
  const send = text => t.api(`threads/${t.id}/send`, { text, images: [], uuid: crypto.randomUUID() });
  await send("shared tool: +echo hi;@decide;?echo hi");
  await until("it works", async () => (await t.api("threads/" + t.id)).items.some(i => i.kind === "tool"));
  await send("Alpha");
  const interrupt = button(t, "Interrupt and send");
  await interrupt.waitFor();
  await t.box.focus();
  await t.find("alpha");
  await interrupt.focus();
  if (way.startsWith("Ctrl")) { await t.page.keyboard.press("Control+f"); await sleep(100); }
  fs.writeFileSync(path.join(t.cwd, "decide"), "");
  await t.page.locator("main .ask").waitFor();
  await sleep(600);
  if (way === "the mouse") await close(t).click();
  else await t.page.keyboard.press("Escape");
  await sleep(600);
  assert(await interrupt.evaluate(el => el === document.activeElement), "focus is on the button");
  await t.page.keyboard.press(key);
  await sleep(300);
  assert.deepEqual(acts, []);
  assert.equal(await t.page.getByText("Press again to interrupt and deny").count(), 1);
}];
for (const early of [true, false]) {
  const when = early ? "before" : "after";
  /** Opens the box while the history is held back, and closes it with Escape before or after it comes. */
  const escape = async (t, id, begin) => {
    let hold = true;
    await t.page.route("**/api/threads/" + id, async r => { while (hold && r.request().method() === "GET") await sleep(20); await r.continue(); });
    await begin();
    await sleep(200);
    await t.page.keyboard.press("Control+f");
    await t.field.waitFor();
    if (early) await t.page.keyboard.press("Escape");
    hold = false;
    await t.view.locator(".row").first().waitFor();
    await sleep(700);
    if (!early) await t.page.keyboard.press("Escape");
    await sleep(400);
  };
  cases[`Escape ${when} the thread is read leaves an unread reply at its start`] = ["write", async t => {
    const unread = async () => (await t.api("state")).threads.find(x => x.id === t.id).unread;
    await t.page.locator("nav .thread").filter({ hasText: "Thread letters" }).click();
    await t.view.getByText("ÅNGSTRÖM på ön").waitFor();
    await t.api(`threads/${t.id}/send`, { text: "lång okapi", images: [], uuid: crypto.randomUUID() });
    await until("an unread reply", async () => (await t.api("state")).threads.some(x => x.id === t.id && x.state === "idle" && x.unread), Boolean, 60_000);
    await escape(t, t.id, () => t.page.reload());
    assert(await t.view.evaluate(v => v.scrollHeight - v.scrollTop - v.clientHeight) > 500, "the end has not been shown");
    assert(await unread());
  }];
  cases[`Escape ${when} the thread is read keeps the old place, and draws no more than that part`] = ["letters", async t => {
    await t.page.addInitScript(() => { window.lines = []; window.WebSocket = class extends WebSocket { constructor(...a) { super(...a); window.lines.push(this); } }; });
    await t.page.reload();
    const go = name => t.page.locator("nav .thread").filter({ hasText: "Thread " + name }).click();
    await go("big");
    await t.view.locator(".row").first().waitFor();
    await t.find("quagga");
    await t.lands("quagga");
    await close(t).click();
    await t.settle();
    const place = async () => (await t.view.getByText("quagga").first().boundingBox())?.y;
    const was = await place();
    await go("letters");
    await t.view.getByText("ÅNGSTRÖM på ön").waitFor();
    // A new line to the server makes the window forget the history, but not the place in it.
    await t.page.evaluate(() => window.lines.at(-1).close());
    await until("a new line", () => t.page.evaluate(() => window.lines.length > 1 && window.lines.at(-1).readyState === 1));
    await sleep(500);
    await escape(t, "big", () => go("big"));
    assert(Math.abs(await place() - was) < 4, "the place");
    const rows = await t.rows();
    assert(rows < 400, `${rows} rows drawn`);
  }];
}
cases["a box opened while the thread is read shows the newest, and Escape goes on following"] = ["steps", async t => {
  let hold = true;
  await t.page.route("**/api/threads/big", async r => { while (hold) await sleep(20); await r.continue(); });
  await t.page.locator("nav .thread").filter({ hasText: "Thread big" }).click();
  await sleep(200);
  await t.page.keyboard.press("Control+f");
  await t.field.waitFor();
  hold = false;
  await t.view.locator(".row").first().waitFor();
  const gap = () => t.view.evaluate(v => v.scrollHeight - v.scrollTop - v.clientHeight);
  await until("the end", gap, n => n < 48);
  await t.page.keyboard.press("Escape");
  await until("the end again", gap, n => n < 2);
}];
cases["taking back the only message after the drawn range leaves nothing later to show"] = ["withdrawn", async t => {
  await t.api(`threads/${t.id}/send`, { text: "långsamt", images: [], uuid: crypto.randomUUID() });
  await until("it works", async () => (await t.api("threads/" + t.id)).items.some(i => i.kind === "tool"));
  const uuid = crypto.randomUUID();
  await t.api(`threads/${t.id}/send`, { text: "Alpha", images: [], uuid });
  await t.view.getByText("Alpha").waitFor();
  // Go far back, and then to the row that has 60 after it. The range drawn around that one ends just before Alpha.
  const said = (await t.view.locator(".row").nth(-61).locator("[data-find]").first().innerText()).split("\n")[0].split(" about")[0] + " about";
  await t.find("message 20 about");
  await t.lands("Message 20 about");
  await t.field.fill(said);
  await t.lands(said);
  const later = button(t, "Show later messages");
  assert.equal(await later.count(), 1);
  assert.equal(await t.view.getByText("Alpha").count(), 0);
  const top = await t.top();
  await t.api(`threads/${t.id}/withdraw`, { uuid });
  await until("nothing later", () => later.count(), n => n === 0);
  assert.equal(await t.top(), top, "the text stays");
  await t.api(`threads/${t.id}/send`, { text: "Beta", images: [], uuid: crypto.randomUUID() });
  await t.view.getByText("Beta").waitFor({ state: "attached" });
  assert.equal(await t.top(), top, "and still does");
}];

for (const [name, size] of Object.entries({ "narrow": { width: 380, height: 700 }, "200 % zoom of the smallest": { width: 380, height: 240, scale: 2 }, "200 % zoom": { width: 640, height: 400, scale: 2 } })) {
  cases[`everything fits: ${name}`] = ["ask", async t => {
    await t.page.locator("main .ask").waitFor();
    await t.find("lov");
    await t.counts("1 of 1");
    await t.lands("lov");
    const edge = t.page.viewportSize();
    for (const part of [t.field, ...["Previous match", "Next match", "Close"].map(name => t.dialog.getByRole("button", { name }))]) {
      const b = await part.boundingBox();
      assert(b.x >= 0 && b.y >= 0 && b.x + b.width <= edge.width && b.y + b.height <= edge.height, JSON.stringify(b));
      if (part !== t.field) assert(b.width >= 24 && b.height >= 24, JSON.stringify(b));
    }
    assert(await t.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await t.shot(name.replace(/\W+/g, "-"));
    await t.page.keyboard.press("Escape");
    assert.equal(await t.focus(), "Message");
    assert.deepEqual(t.acts, []);
  }, size];
}

const timed = "10,000 messages while an agent writes";
cases[timed] = ["big", async t => {
  const { page } = t;
  await t.box.fill("lång");
  await until("can send", () => page.locator("main .composer .send").isEnabled());
  await t.box.press("Enter");
  await until("it writes", () => page.locator("main .view .writing").count());
  // The longest time between two frames, and how much the agent wrote meanwhile.
  const watch = ms => page.evaluate(async ms => {
    const last = () => [...document.querySelectorAll("main .view .answer")].at(-1).textContent.length;
    const [began, from] = [performance.now(), last()];
    const gaps = [];
    for (let at = began; at - began < ms;) {
      const now = await new Promise(requestAnimationFrame);
      gaps.push(now - at);
      at = now;
    }
    gaps.sort((a, b) => b - a);
    return { longest: Math.round(gaps[0]), frames: gaps.length, wrote: last() - from };
  }, ms);
  const time = async act => { const from = performance.now(); await act(); return Math.round(performance.now() - from); };
  const plain = await watch(2000);
  await page.keyboard.press("Control+f");
  const watching = watch(2000);
  let firstMatch;
  const firstCount = await time(async () => {
    firstMatch = await time(async () => { await t.field.fill("lantern"); await t.lands("lantern"); });
    await until("a count", t.count, s => / of 9,99/.test(s));
  });
  const searching = await watching;
  const open = await watch(2000);
  const far = await time(async () => { await t.field.fill("zebrafirst"); await t.lands("zebrafirst"); });
  const next = [];
  await t.field.fill("lantern");
  await until("a count", t.count, s => / of 9,99/.test(s));
  for (let i = 0; i < 10; i++) {
    const before = await t.count();
    next.push(await time(async () => { await page.keyboard.press("Enter"); await until("a step", t.count, s => s !== before); }));
  }
  const broad = await time(async () => { await t.field.fill("e"); await until("a count", t.count, s => Number(s.split(" of ")[1]?.replace(",", "")) > 20_000); });
  const step = Math.max(far, ...next);
  console.log("     " + JSON.stringify({ plain, firstMatch, firstCount, searching, open, far, next: [...next].sort((a, b) => a - b)[5], broad }));
  for (const w of [plain, searching, open]) assert(w.wrote > 100, "the agent writes during the measurement");
  assert(firstCount < LIMITS.firstCount, `first count ${firstCount} ms`);
  assert(firstMatch < LIMITS.step, `first match ${firstMatch} ms`);
  assert(broad < LIMITS.firstCount, `one letter ${broad} ms`);
  assert(step < LIMITS.step, `step ${step} ms`);
  for (const w of [searching, open]) assert(w.longest < Math.max(LIMITS.pause, plain.longest * 2), `the window stood still for ${w.longest} ms`);
  await page.keyboard.press("Escape");
}];

// ---- Running them ----

async function run(browser, engine, server, name) {
  const [kind, test, size] = cases[name];
  let t, failed;
  try {
    let id = kind, cwd = server.home;
    if (!seeds[kind]) {
      cwd = fs.mkdtempSync(path.join(server.home, "project-"));
      await server.api("trust", { cwd });
      ({ id } = await server.api("threads", { cwd, text: kind === "ask" ? "lov" : "hej", images: [], uuid: crypto.randomUUID() }));
      const state = kind === "ask" ? "needs_you" : "idle";
      await until(state, async () => (await server.api("threads/" + id)).items.some(i => kind === "ask" ? i.kind === "ask" : i.kind === "turn"));
    }
    t = await open(browser, server, id, size);
    t.cwd = cwd;
    t.shot = what => process.env.SHOTS && t.page.screenshot({ path: `${process.env.SHOTS}${engine}-${what}.png` });
    await test(t);
    assert.deepEqual(t.errors, []);
  } catch (e) {
    failed = `${name}: ${e.message}`;
    await t?.shot("failed-" + name.replace(/\W+/g, "-"))?.catch(() => {});
  }
  await t?.context.close();
  console.log(failed ? "FAIL " + failed : "ok   " + name);
  return failed;
}

async function check(engine, names) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-find-"));
  let child, exited, browser;
  const server = { home };
  const start = async () => {
    fs.rmSync(path.join(home, "port"), { force: true });
    child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true, env: { ...process.env, HOME: home, USERPROFILE: home,
      STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "12" } });
    exited = new Promise((ok, no) => { child.once("exit", ok); child.once("error", no); });
    exited.catch(() => {});
    server.port = await until("styrd starts", () => fs.existsSync(path.join(home, "port")) && fs.readFileSync(path.join(home, "port"), "utf8").trim());
    server.token = fs.readFileSync(path.join(home, "token"), "utf8").trim();
    server.api = async (url, data) => {
      const r = await fetch(`http://127.0.0.1:${server.port}/api/${url}`, { method: data ? "POST" : "GET",
        headers: { authorization: "Bearer " + server.token, "content-type": "application/json" }, body: JSON.stringify(data) });
      assert.equal(r.status, 200, url.replace(/[0-9a-f-]{20,}/g, "id"));
      return r.json();
    };
  };
  const stop = async () => {
    if (!child) return;
    await server.api?.("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
    await exited;
  };
  try {
    // The server makes its own database. The history goes in while it is closed.
    await start();
    await stop();
    seed(home);
    await start();
    await server.api("trust", { cwd: home });
    browser = await engines[engine].launch(engine === "chrome" ? { channel: "chrome" } : {});
    console.log(engine, browser.version());
    const failed = [], left = names.filter(name => name !== timed);
    // Firefox gives only one window the focus, and the others no focus events or clicks from the keyboard.
    await Promise.all(Array.from({ length: engine === "firefox" ? 1 : 3 }, async () => { while (left.length) failed.push(await run(browser, engine, server, left.shift())); }));
    // Alone, so that nothing else is in what it measures.
    if (names.includes(timed)) failed.push(await run(browser, engine, server, timed));
    assert.equal(failed.filter(Boolean).length, 0, `${engine}: ${failed.filter(Boolean).length} failed`);
  } finally {
    await browser?.close();
    await stop();
    fs.rmSync(home, { recursive: true, force: true });
  }
  require("./probe-result.cjs")("find-in-thread", engine);
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  // "red:" runs every case that begins with it.
  const names = process.argv[2]?.endsWith(":") ? Object.keys(cases).filter(name => name.startsWith(process.argv[2])) : process.argv[2] ? [process.argv[2]] : Object.keys(cases);
  assert(names.every(name => cases[name]), "No such case. Choose from:\n" + Object.keys(cases).join("\n"));
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  await new Promise(ok => windowServer.listen(0, "127.0.0.1", ok));
  windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
  try {
    for (const engine of chosen) await check(engine, names);
  } finally {
    windowServer.closeAllConnections();
    await new Promise(ok => windowServer.close(ok));
  }
})().catch(e => { console.error(e.message); process.exitCode = 1; });
