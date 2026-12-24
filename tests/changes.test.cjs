// What a thread changed, from the message to the view with every file. Runs the built window in Chrome against a private
// loopback styrd and fake_claude for each case, with real Git in scratch folders. Needs `cargo build -p styrd`, the built app
// and playwright-core on NODE_PATH. CHROME selects another browser program. SHOTS is a file prefix for screenshots.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync, spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const fake = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "fake_claude");
const styrd = path.join(path.dirname(fake), "styrd");
const dist = path.resolve(process.env.APP_DIST || "app/dist");
let windowOrigin;

const git = (cwd, ...args) => execFileSync("git", ["-c", "user.name=T", "-c", "user.email=t@example.invalid", ...args], { cwd, encoding: "utf8" });
const line = t => t.page.locator(".foot .line button");
const view = t => t.page.locator("dialog[open]");
const file = (t, name) => view(t).locator("li").filter({ has: t.page.locator(".path", { hasText: name }) });
async function shot({ page }, name) {
  if (process.env.SHOTS) await page.screenshot({ path: `${process.env.SHOTS}${name}.png` });
}
async function write(t, text = "skriv filer") {
  await t.box.fill(text);
  await t.box.press("Enter");
  await line(t).waitFor();
}
/** Nothing sticks out to the side, in the window or in the view. */
const fits = page => page.evaluate(() => [document.documentElement, document.querySelector("dialog[open]"), document.querySelector("dialog[open] .all")]
  .every(el => el.scrollWidth <= el.clientWidth));

const cases = {
  "a finished task shows its files and lines, by keyboard only": async t => {
    fs.writeFileSync(path.join(t.cwd, "mine.txt"), "my own work\n");
    await write(t);
    await t.page.getByText("Done after").or(t.page.getByText(/^Done$/)).first().waitFor();
    await line(t).filter({ hasText: "3 changed files" }).waitFor();
    await shot(t, "line");
    // One step back from the message box, past nothing else.
    await t.box.focus();
    await t.page.keyboard.press("Shift+Tab");
    assert.ok(await line(t).evaluate(el => el === document.activeElement));
    await t.page.keyboard.press("Enter");
    await file(t, "greeting.txt").getByText("+ Hello").waitFor();
    await shot(t, "view");
    const words = await view(t).innerText();
    assert.match(words, /Compared with how this folder looked when the agent started/);
    assert.match(words, /1 file with changes from before the agent started, and the same now, is left out/);
    assert.ok(!words.includes("mine.txt"), "the user's own work is not told as the agent's");
    assert.match(await file(t, "greeting.txt").innerText(), /New, not in Git yet/);
    assert.match(await file(t, "logo.png").innerText(), /New picture, not in Git yet/);
    assert.match(await file(t, "README.md").innerText(), /Changed/);
    const button = file(t, "README.md").getByRole("button");
    assert.equal(await button.getAttribute("aria-expanded"), "true");
    while (!await button.evaluate(el => el === document.activeElement)) await t.page.keyboard.press("Tab");
    await t.page.keyboard.press("Space");
    assert.equal(await button.getAttribute("aria-expanded"), "false");
    await t.page.keyboard.press("Escape");
    await view(t).waitFor({ state: "detached" });
    assert.ok(await line(t).evaluate(el => el === document.activeElement), "back where the user was");
  },
  "nothing is asked for between turns or while the agent works": async t => {
    await write(t);
    await sleep(500);
    const before = t.asked.length;
    assert.equal(before, 1, "once, when the turn ended");
    await t.box.fill("långsamt");
    await t.box.press("Enter");
    await t.page.locator(".now").waitFor();
    await sleep(2500);
    assert.equal(t.asked.length, before);
    assert.equal(await line(t).count(), 0);
    fs.writeFileSync(path.join(t.cwd, "go"), "");
    await line(t).filter({ hasText: "4 changed files" }).waitFor();
    assert.equal(t.asked.length, before + 1);
    // Another thread and back reads nothing again.
    await t.page.keyboard.press("Control+n");
    await t.page.locator("nav button.thread").first().click();
    await line(t).filter({ hasText: "4 changed files" }).waitFor();
    await sleep(300);
    assert.equal(t.asked.length, before + 1);
  },
  "an open view scrolls with the keys, keeps Esc to itself and is read again when the turn ends": async t => {
    fs.writeFileSync(path.join(t.cwd, "README.md"), "");
    git(t.cwd, "commit", "-qam", "Empty");
    await write(t);
    fs.writeFileSync(path.join(t.cwd, "README.md"), "a line\n".repeat(300));
    await line(t).click();
    await view(t).getByText("+302").or(view(t).getByText("+300")).first().waitFor();
    const top = () => view(t).locator(".all").evaluate(el => el.scrollTop);
    await t.page.keyboard.press("PageDown");
    await sleep(400);
    assert.ok(await top() > 200, "Page Down scrolls the files, not the thread behind them");
    await t.post(`threads/${t.thread().id}/send`, { uuid: crypto.randomUUID(), text: "långsamt" });
    await view(t).getByText("The agent is working. This is from before").waitFor();
    fs.writeFileSync(path.join(t.cwd, "later.txt"), "later\n");
    fs.writeFileSync(path.join(t.cwd, "go"), "");
    await file(t, "later.txt").waitFor();
    fs.rmSync(path.join(t.cwd, "go"));
    await t.post(`threads/${t.thread().id}/send`, { uuid: crypto.randomUUID(), text: "långsamt" });
    await view(t).getByText("The agent is working").waitFor();
    await t.page.keyboard.press("Escape");
    await view(t).waitFor({ state: "detached" });
    await sleep(300);
    assert.equal(t.thread().state, "working", "Esc closed the view and did not stop the agent");
    fs.writeFileSync(path.join(t.cwd, "go"), "");
  },
  "a question behind the open view is told, and no key in the view answers it": async t => {
    await write(t);
    await line(t).click();
    await file(t, "greeting.txt").waitFor();
    await t.post(`threads/${t.thread().id}/send`, { uuid: crypto.randomUUID(), text: "lov" });
    await view(t).getByText("The agent is waiting for you").waitFor();
    await sleep(500);
    for (const key of ["1", "Enter", "ArrowDown", "3"]) await t.page.keyboard.press(key);
    await sleep(300);
    assert.equal(t.thread().state, "needs_you");
    assert.equal(await t.page.locator(".ask .marked").count(), 0);
    await t.page.keyboard.press("Escape");
    await t.page.locator(".ask").waitFor();
    assert.equal(t.thread().state, "needs_you");
  },
  "names and content stay text": async t => {
    await write(t);
    const odd = "<img src=x onerror=document.title='bad'>.txt";
    fs.writeFileSync(path.join(t.cwd, odd), "<script>document.title='bad'</script>\n");
    fs.writeFileSync(path.join(t.cwd, "a\u202Etxt.exe"), "x\u202Ey\n");
    await line(t).click();
    await file(t, odd).getByText("<script>").waitFor();
    assert.match(await view(t).innerText(), /a⟨U\+202E⟩txt\.exe/);
    assert.match(await view(t).innerText(), /\+ x⟨U\+202E⟩y/);
    assert.equal(await view(t).locator("img, script").count(), 0);
    assert.ok(!(await t.page.title()).includes("bad"));
  },
  "a slow disk does not hold up the chat, and leaving stops the reading": async t => {
    let left = 0;
    t.page.on("requestfailed", r => r.url().includes("/changes") && left++);
    await t.page.route(/\/changes/, () => {}); // Never answered.
    await t.box.fill("hej");
    await t.box.press("Enter");
    await t.page.getByText("Du skrev: hej").waitFor();
    const since = Date.now();
    await t.box.fill("igen");
    await t.box.press("Enter");
    await t.page.getByText("Du skrev: igen").waitFor();
    assert.ok(Date.now() - since < 1500, "the next answer came at once");
    await t.page.keyboard.press("Control+n");
    await sleep(200);
    assert.ok(left >= 2, "an answer nobody waits for is hung up on");
  },
  "a separate copy is compared with where its branch began": async t => {
    const { id } = await t.post("threads", { cwd: t.cwd, copy: true, uuid: crypto.randomUUID(), text: "skriv filer" });
    await t.page.locator("nav button.thread").first().click();
    await line(t).filter({ hasText: "3 changed files" }).waitFor();
    const copy = t.thread().cwd;
    assert.ok(copy.includes(".claude"), id);
    git(copy, "add", "-A");
    git(copy, "commit", "-qm", "Done");
    await line(t).click();
    await view(t).getByText(/where this thread's branch began/).waitFor();
    await file(t, "greeting.txt").getByText("New", { exact: true }).waitFor();
  },
  "a folder without Git says so": async t => {
    fs.rmSync(path.join(t.cwd, ".git"), { recursive: true });
    await t.box.fill("hej");
    await t.box.press("Enter");
    await t.page.getByText("Changes are not shown, since this folder is not a Git project.").waitFor();
  },
  "an older server is not asked": async t => {
    await t.page.route(/\/api\/state/, async route => {
      const response = await route.fetch();
      const { changes, ...older } = await response.json();
      assert.equal(changes, 1);
      await route.fulfill({ response, json: older });
    });
    await t.page.reload();
    await t.page.getByRole("button", { name: "Choose folder" }).waitFor();
    await t.box.fill("skriv filer");
    await t.box.press("Enter");
    await t.page.getByRole("button", { name: "Copy reply" }).waitFor();
    await sleep(300);
    assert.equal(t.asked.length, 0);
    assert.equal(await t.page.locator(".foot .line").count(), 0);
  },
  "it fits a narrow window, a zoomed one and a light desktop": async t => {
    const long = "a/rather/long/way/to/a/file/that/does/not/fit/" + "x".repeat(90) + ".txt";
    fs.mkdirSync(path.join(t.cwd, path.dirname(long)), { recursive: true });
    await write(t);
    fs.writeFileSync(path.join(t.cwd, long), "word ".repeat(200) + "\n" + "y".repeat(400) + "\n");
    for (const [name, width, height] of [["wide", 1600, 1000], ["smallest", 760, 480], ["zoomed", 380, 240], ["narrow", 400, 700]]) {
      await t.page.setViewportSize({ width, height });
      await t.page.emulateMedia({ colorScheme: name === "narrow" ? "light" : "dark" });
      await sleep(150);
      await shot(t, name + "-line");
      await line(t).click();
      await file(t, "xxxx").waitFor();
      assert.ok(await fits(t.page), `${name}: something sticks out`);
      for (const button of await view(t).locator("header button").all()) {
        const box = await button.boundingBox();
        assert.ok(box.x >= 0 && box.x + box.width <= width && box.y + box.height <= height, `${name}: a button is outside`);
      }
      await shot(t, name + "-view");
      await t.page.keyboard.press("Escape");
    }
  },
};

async function run(browser, name) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-changes-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
  git(cwd, "init", "-q", "-b", "main");
  fs.writeFileSync(path.join(cwd, "README.md"), "# Greetings\n\nA small project.\n");
  fs.writeFileSync(path.join(cwd, ".gitignore"), ".claude/\n");
  git(cwd, "add", "-A");
  git(cwd, "commit", "-qm", "Start");
  const child = spawn(styrd, [], { stdio: "ignore", env: { ...process.env, HOME: home, STYR_HOME: home, STYR_PORT: "0",
    STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: fake, FAKE_PACE: "1" } });
  const exited = new Promise(resolve => { child.once("exit", resolve); child.once("error", resolve); });
  let context, post, failed;
  try {
    for (let i = 0; !fs.existsSync(path.join(home, "port")) || !fs.readFileSync(path.join(home, "port"), "utf8"); i++) {
      assert.ok(i < 200, "styrd did not start");
      await sleep(50);
    }
    const [port, token] = ["port", "token"].map(f => fs.readFileSync(path.join(home, f), "utf8").trim());
    const headers = { authorization: "Bearer " + token, "content-type": "application/json" };
    post = async (url, data) => {
      const r = await fetch(`http://127.0.0.1:${port}/api/${url}`, { method: "POST", headers, body: JSON.stringify(data) });
      assert.equal(r.status, 200, url);
      return r.json();
    };
    await post("trust", { cwd });
    const { DatabaseSync } = require("node:sqlite");
    const thread = () => {
      const db = new DatabaseSync(path.join(home, "styr.db"), { readOnly: true });
      try { return JSON.parse(db.prepare("SELECT data FROM threads").get().data); } finally { db.close(); }
    };
    context = await browser.newContext({ viewport: { width: 1200, height: 800 }, deviceScaleFactor: process.env.SHOTS ? 2 : 1 });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const asked = [];
    const errors = [];
    page.on("request", r => r.url().includes("/changes") && r.method() === "GET" && asked.push(r.url()));
    page.on("pageerror", e => errors.push(e.message));
    await page.addInitScript(folder => { localStorage.folder = folder; }, cwd);
    await page.goto(`${windowOrigin}/#port=${port}&token=${token}`);
    await page.getByRole("button", { name: "Choose folder" }).waitFor();
    await sleep(300);
    await cases[name]({ page, box: page.locator("main .composer textarea"), cwd, asked, post, thread });
    assert.deepEqual(errors, []);
  } catch (e) { failed = `${name}: ${e.message.split("\n").slice(0, 3).join(" ")}`; }
  finally {
    await context?.close();
    await post?.("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
    await exited;
    fs.rmSync(home, { recursive: true, force: true });
  }
  console.log(failed ? "FAIL " + failed : "ok   " + name);
  return failed;
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const at = path.join(dist, name === "/" ? "index.html" : name);
    if (!at.startsWith(dist + path.sep) || !fs.existsSync(at)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(at)] || "application/octet-stream" });
    res.end(fs.readFileSync(at));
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
})().catch(e => { console.error(e.message); process.exitCode = 1; });
