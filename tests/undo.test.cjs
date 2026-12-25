// Undo from a message, used as its user does: with the mouse, in a narrow window and with the keyboard only.
// Runs the built window in Chrome against a private loopback styrd and fake_claude for each case, with scratch projects only.
// Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH. CHROME names another browser program, and SHOTS
// a folder for pictures. Name a case to run only that.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn, execFileSync } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const target = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(target, name + (process.platform === "win32" ? ".exe" : ""));
const dist = path.resolve(process.env.APP_DIST || "app/dist");
let windowOrigin;

async function until(what, get) {
  for (let i = 0; i < 200; i++) {
    const got = await get();
    if (got) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

/** Every file in the copy, byte for byte, without Git's own. */
function files(root) {
  const found = {};
  for (const name of fs.readdirSync(root, { recursive: true })) {
    if (name.split(path.sep)[0] === ".git") continue;
    const at = path.join(root, name);
    if (fs.lstatSync(at).isFile()) found[name.replaceAll(path.sep, "/")] = fs.readFileSync(at, "base64");
  }
  return found;
}

const undoAt = (page, n) => page.locator("main .row.mine").nth(n).getByRole("button", { name: "Undo from here" });
const dialog = page => page.locator("dialog[open]");
const listed = page => dialog(page).locator("li").allInnerTexts();
const picture = async (page, name) => {
  if (!process.env.SHOTS) return;
  await sleep(150);
  await page.screenshot({ path: path.join(process.env.SHOTS, name + ".png") });
};
const EDITED = ["README.md", "old.txt", "made/by agent.txt"];

const cases = {
  "files go back, exactly as shown, and forward again": async t => {
    const before = files(t.copy);
    await t.say("edit files");
    const work = files(t.copy);
    assert.notDeepEqual(work, before);
    await picture(t.page, "thread");
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).waitFor();
    assert.deepEqual((await listed(t.page)).sort(), [...EDITED].sort());
    assert.deepEqual(files(t.copy), work, "looking changes nothing");
    await picture(t.page, "look");
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).click();
    await t.page.getByText("You put 3 files back to before “edit files”.").waitFor();
    assert.deepEqual(files(t.copy), before);
    assert.ok(await t.box.evaluate(el => el === document.activeElement), "ready to tell the agent");
    await picture(t.page, "done");
    await t.page.getByRole("button", { name: "Undo this" }).click();
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).click();
    await t.page.getByText("You undid that. 3 files changed.").waitFor();
    assert.deepEqual(files(t.copy), work);
    // The same after a reload: nothing of it is only in the window.
    await t.page.reload();
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).waitFor();
  },
  "the line about changed files follows an undo": async t => {
    const line = text => t.page.locator(".foot .line button").filter({ hasText: text }).waitFor();
    await t.say("edit files");
    await line(/^3 changed files/);
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).click();
    await t.page.getByText("You put 3 files back").waitFor();
    await line(/^No changed files/);
    await t.page.getByRole("button", { name: "Undo this" }).click();
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).click();
    await t.page.getByText("You undid that").waitFor();
    await line(/^3 changed files/);
  },
  "with the keyboard only": async t => {
    const before = files(t.copy);
    await t.say("edit files");
    const work = files(t.copy);
    const { page } = t;
    const on = () => page.evaluate(() => document.activeElement.innerText || document.activeElement.className || document.activeElement.tagName);
    // Backwards from the message box, the last message comes first.
    for (let i = 0; i < 30 && (await on()) !== "Undo from here"; i++) await page.keyboard.press("Shift+Tab");
    assert.equal(await on(), "Undo from here");
    await page.keyboard.press("Enter");
    await dialog(page).getByRole("button", { name: "Put back 3 files" }).waitFor();
    assert.equal(await on(), "Cancel", "Enter twice must not put anything back");
    // Keys for the thread behind do nothing there.
    await page.keyboard.press("Control+e");
    await page.keyboard.press("PageUp");
    await page.keyboard.press("x");
    assert.equal(await t.box.inputValue(), "");
    await page.keyboard.press("Escape");
    assert.equal(await dialog(page).count(), 0);
    assert.equal(await on(), "Undo from here");
    assert.equal((await t.api("state")).threads[0].archived, false);
    assert.deepEqual(files(t.copy), work);
    await page.keyboard.press("Enter");
    await dialog(page).getByRole("button", { name: "Put back 3 files" }).waitFor();
    await page.keyboard.press("Tab");
    await picture(page, "keyboard");
    assert.equal(await on(), "Put back 3 files");
    await page.keyboard.press("Enter");
    await page.getByText("You put 3 files back").waitFor();
    assert.deepEqual(files(t.copy), before);
  },
  "in a narrow window, a low one and with many files": async t => {
    for (let n = 0; n < 60; n++) t.put(`src/a rather long folder name/another one inside it/file number ${n}.ts`, "x");
    await t.say("hello");
    for (let n = 0; n < 60; n++) t.put(`src/a rather long folder name/another one inside it/file number ${n}.ts`, "y");
    for (const [name, width, height] of [["narrow", 380, 640], ["zoomed", 320, 256], ["wide", 1280, 800]]) {
      await t.page.setViewportSize({ width, height });
      await undoAt(t.page, 1).click();
      const yes = dialog(t.page).getByRole("button", { name: "Put back 60 files" });
      await yes.waitFor();
      await picture(t.page, name);
      const { over, box } = await dialog(t.page).evaluate(el => ({ over: el.scrollWidth - el.clientWidth, box: el.getBoundingClientRect().toJSON() }));
      assert.ok(over <= 0, `${name}: ${over} px beside the edge`);
      assert.ok(box.left >= 0 && box.right <= width && box.top >= 0 && box.bottom <= height, `${name}: ${JSON.stringify(box)}`);
      await yes.click({ trial: true });
      await dialog(t.page).getByRole("button", { name: "Cancel" }).click();
      assert.ok(await t.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), name);
    }
  },
  "a file changed since the look is kept": async t => {
    await t.say("edit files");
    await undoAt(t.page, 1).click();
    const yes = dialog(t.page).getByRole("button", { name: "Put back 3 files" });
    await yes.waitFor();
    t.put("README.md", "mine, just now");
    const now = files(t.copy);
    await yes.click();
    await dialog(t.page).getByText("The files have changed since you looked").waitFor();
    assert.deepEqual(files(t.copy), now);
    await picture(t.page, "changed");
    await dialog(t.page).getByRole("button", { name: "Look again" }).click();
    await yes.click();
    await t.page.getByText("You put 3 files back").waitFor();
    // And what was written just now is not lost either.
    await t.page.getByRole("button", { name: "Undo this" }).click();
    await yes.click();
    await t.page.getByText("You undid that").waitFor();
    assert.deepEqual(files(t.copy), now);
  },
  "commits stay and are told": async t => {
    await t.say("commit files");
    const head = t.git("rev-parse", "HEAD");
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByText("1 commit has been made since then and will stay.").waitFor();
    await picture(t.page, "commits");
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).click();
    await t.page.getByText("You put 3 files back").waitFor();
    assert.equal(t.git("rev-parse", "HEAD"), head);
  },
  "not while the agent works": async t => {
    await t.box.fill("långsamt");
    await t.box.press("Enter");
    await until("work", async () => (await t.api("state")).threads[0].state === "working");
    assert.ok(await undoAt(t.page, 0).isDisabled());
    // Neither when it begins behind an open list.
    await t.page.getByRole("button", { name: "Stop agent" }).click();
    await until("rest", async () => (await t.api("state")).threads[0].state !== "working");
    t.put("more.txt", "x");
    await undoAt(t.page, 0).click();
    const yes = dialog(t.page).getByRole("button", { name: /Put back/ });
    await yes.waitFor();
    await t.api("threads/" + t.id + "/send", { text: "långsamt", uuid: crypto.randomUUID() });
    await yes.click();
    await dialog(t.page).getByText("The agent is working.").waitFor();
    assert.ok(fs.existsSync(path.join(t.copy, "more.txt")));
  },
  "a message without an undo point is sent and says why": async t => {
    fs.rmSync(path.join(t.store, "objects"), { recursive: true });
    fs.writeFileSync(path.join(t.store, "objects"), "in the way");
    await t.say("edit files");
    const row = t.page.locator("main .row.mine").nth(1);
    await row.getByRole("button", { name: "No undo here" }).click();
    await row.getByText("Styr could not save the files.").waitFor();
    await picture(t.page, "missing");
    assert.equal(await undoAt(t.page, 0).count(), 1, "the one before it still has its own");
  },
  "cut off halfway is told, with both ways out": async t => {
    await t.say("edit files");
    const work = files(t.copy);
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByRole("button", { name: "Put back 3 files" }).click();
    await t.page.getByText("You put 3 files back").waitFor();
    // As a kill leaves it: some files back, some not, and nothing that says it was finished.
    const done = fs.readdirSync(path.join(t.store, "points")).find(name => name.startsWith("done-"));
    fs.rmSync(path.join(t.store, "points", done));
    fs.writeFileSync(path.join(t.copy, "README.md"), Buffer.from(work["README.md"], "base64"));
    await t.page.reload();
    await t.page.getByText("Putting files back was cut off halfway. Nothing is lost.").waitFor();
    await picture(t.page, "cut");
    await t.page.getByRole("button", { name: "Finish it" }).click();
    await dialog(t.page).getByText("edit files").waitFor();
    await dialog(t.page).getByRole("button", { name: "Put back 1 file" }).waitFor();
    assert.deepEqual(await listed(t.page), ["README.md"]);
    await dialog(t.page).getByRole("button", { name: "Cancel" }).click();
    await t.page.getByRole("button", { name: "Undo it" }).click();
    await dialog(t.page).getByRole("button", { name: "Put back 2 files" }).click();
    await t.page.getByText("You undid that").waitFor();
    assert.deepEqual(files(t.copy), work);
    assert.equal(await t.page.getByText("cut off halfway").count(), 0);
  },
  "the user's own folder has no undo and says why": async t => {
    const { id } = await t.api("threads", { cwd: t.project, text: "edit files", uuid: crypto.randomUUID() });
    await t.page.evaluate(id => { localStorage.open = id; }, id);
    await t.page.reload();
    await t.page.getByText("edit files").first().waitFor();
    await t.page.getByRole("button", { name: "No undo" }).click();
    await t.page.getByText("Undo needs a separate copy.").waitFor();
    await picture(t.page, "own");
    assert.equal(await undoAt(t.page, 0).count(), 0);
  },
  "an older server is not asked for undo": async t => {
    const asked = [];
    t.page.on("request", r => r.url().includes("/undo") && asked.push(r.url()));
    await t.page.route("**/api/state", async route => {
      const answer = await route.fetch();
      const { undo, ...rest } = await answer.json();
      await route.fulfill({ response: answer, json: rest });
    });
    await t.page.reload();
    await t.say("hello");
    assert.deepEqual(asked, []);
    // With APP_DIST or CARGO_TARGET_DIR from an older build, this case also tries that window or server.
  },
  "an ignored file that changed is told": async t => {
    fs.writeFileSync(path.join(t.project, ".git/info/exclude"), ".env\n");
    t.put(".env", "KEY=the user's");
    await t.say("hello again");
    t.put(".env", "overwritten by the agent");
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByRole("button", { name: "Close" }).waitFor();
    await dialog(t.page).getByText("Nothing to put back").waitFor();
    await picture(t.page, "ignored");
    const text = await dialog(t.page).innerText();
    assert.match(text, /Files that Git ignored then were not saved/, "the window says: " + text.replaceAll("\n", " | "));
  },
  "a name that turns the text around is spelled out": async t => {
    await t.say("hello again");
    t.put("safe\u202Egnp.exe", "x");
    await undoAt(t.page, 1).click();
    await dialog(t.page).getByRole("button", { name: /Put back 1 file/ }).waitFor();
    const text = (await listed(t.page)).join();
    assert.ok(!text.includes("\u202E"), "raw direction character in the list: " + JSON.stringify(text));
  },
};

async function run(browser, name) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "styr-undo-"));
  const [home, project] = [path.join(dir, "home"), path.join(dir, "project")];
  fs.mkdirSync(project);
  const git = cwd => (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd, encoding: "utf8" });
  fs.writeFileSync(path.join(project, "README.md"), "as it was\n");
  fs.writeFileSync(path.join(project, "old.txt"), "old\n");
  for (const args of [["init", "-q"], ["add", "-A"], ["commit", "-qm", "x"]]) git(project)(...args);
  const child = spawn(exe("styrd"), {
    env: { ...process.env, HOME: dir, USERPROFILE: dir, STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "0.2" },
    stdio: "ignore",
  });
  const exited = new Promise(resolve => child.once("exit", resolve));
  let context, api, failed;
  try {
    const port = await until("the server", () => fs.existsSync(path.join(home, "port")) && fs.readFileSync(path.join(home, "port"), "utf8"));
    const token = fs.readFileSync(path.join(home, "token"), "utf8");
    api = async (url, body) => {
      const r = await fetch(`http://127.0.0.1:${port}/api/${url}`, { method: body ? "POST" : "GET", headers: { authorization: `Bearer ${token}`, "content-type": "application/json" }, body: body && JSON.stringify(body) });
      if (!r.ok) throw Error(url + " " + r.status);
      return r.json();
    };
    await api("trust", { cwd: project });
    const { id } = await api("threads", { cwd: project, text: "hello", uuid: crypto.randomUUID(), copy: true });
    const idle = () => until("rest", async () => (await api("state")).threads.find(t => t.id === id).state === "idle");
    await idle();
    const copy = (await api("state")).threads.find(t => t.id === id).cwd;
    context = await browser.newContext({ viewport: { width: 1280, height: 800 }, deviceScaleFactor: process.env.SHOTS ? 2 : 1 });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const errors = [];
    page.on("pageerror", e => errors.push(e.name + ": " + e.message));
    await page.addInitScript(id => { localStorage.open ??= id; }, id);
    await page.goto(`${windowOrigin}/#port=${port}&token=${token}`);
    const box = page.locator("main .composer textarea");
    await box.waitFor();
    const turns = async () => (await api("threads/" + id)).items.filter(i => i.kind === "turn").length;
    const say = async text => {
      const before = await turns();
      await box.fill(text);
      await box.press("Enter");
      await until("the answer", async () => await turns() > before);
      await page.locator("main .row.turn").nth(before).waitFor();
    };
    const put = (name, text) => (fs.mkdirSync(path.dirname(path.join(copy, name)), { recursive: true }), fs.writeFileSync(path.join(copy, name), text));
    const store = path.join(project, ".git", "worktrees", path.basename(copy), "styr-undo");
    await cases[name]({ page, box, api, id, copy, project, store, say, put, git: git(copy) });
    assert.deepEqual(errors, []);
  } catch (e) {
    // The address holds the key.
    failed = `${name}\n  ${e.message.replaceAll(/token=\w+/g, "token=…").split("\n").slice(0, 12).join("\n  ")}\n  ${e.stack.split("\n").find(l => l.includes("undo.test.cjs:"))}`;
  } finally {
    await context?.close();
    await api?.("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
    await exited;
    fs.rmSync(dir, { recursive: true, force: true, maxRetries: 5 });
  }
  console.log(failed ? "FAIL " + failed : "ok   " + name);
  return failed;
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  let browser;
  try {
    await new Promise(resolve => windowServer.listen(0, "127.0.0.1", resolve));
    windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
    browser = await chromium.launch(process.env.CHROME ? { executablePath: process.env.CHROME } : { channel: "chrome" });
    console.log("Chrome", browser.version());
    const wanted = process.argv.slice(2);
    for (const name of wanted) assert.ok(cases[name], "Unknown case: " + name);
    const left = wanted.length ? wanted : Object.keys(cases), failed = [];
    await Promise.all(Array.from({ length: 3 }, async () => {
      while (left.length) failed.push(await run(browser, left.shift()));
    }));
    assert.equal(failed.filter(Boolean).length, 0, "\n" + failed.filter(Boolean).join("\n"));
  } finally {
    await browser?.close();
    windowServer.closeAllConnections();
    await new Promise(resolve => windowServer.close(resolve));
  }
})().catch(e => { console.error(e.message.split("\n")[1] ?? e.message); process.exitCode = 1; });
