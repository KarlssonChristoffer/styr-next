// Moving a conversation between a terminal and Styr, as its user does it: with the mouse, with the keyboard only and in a narrow window.
// Runs the built window in Chrome against a private loopback styrd and fake_claude, with made-up conversations in a scratch home.
// Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH. CHROME names another browser, SHOTS keeps pictures.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const fake = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "fake_claude");
const dist = path.resolve("app/dist");
const SHOTS = process.env.SHOTS;
const id = n => `${String(n).padStart(8, "0")}-1111-4111-8111-111111111111`;
const carryOn = "Continue a conversation from the terminal";
const LONG = "Move the totals in the receipt so that they line up, also when the name of a product is so long that it takes two lines";
let origin;

async function until(what, get) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (got) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

const cases = {
  "the command is asked for once": [{ width: 1200, height: 800 }, 0, async t => {
    const { page, box } = t;
    let asked = 0;
    page.on("request", r => { if (r.method() === "POST" && r.url().endsWith("/terminal")) asked++; });
    await box.fill("Begin here");
    await box.press("Enter");
    await page.locator("main .row.turn").waitFor();
    await page.getByRole("button", { name: "Continue in a terminal" }).click();
    await page.getByRole("button", { name: /^Copy for/ }).first().waitFor();
    await sleep(1500);
    assert.equal(asked, 1, "each one lets go of the agent, saves the thread and tells every window");
  }],
  "a conversation goes on with the keyboard only, and is then in Styr": [{ width: 1200, height: 800 }, 3, async t => {
    const { page, box } = t;
    const open = page.getByRole("button", { name: carryOn });
    await open.focus();
    await page.keyboard.press("Enter");
    await page.getByRole("option").first().waitFor();
    await t.shot("list");
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await page.getByRole("heading", { name: /Continuing/ }).waitFor();
    assert.ok(await box.evaluate(el => el === document.activeElement), "the message box has the focus");
    await page.keyboard.type("Go on with it");
    await t.shot("chosen");
    await page.keyboard.press("Enter");
    await page.locator("main .row.turn").waitFor();
    const [thread] = await t.threads();
    assert.equal(thread.session, id(1), "the second latest was chosen");
    assert.match(await page.locator("main").innerText(), /What was said before is not shown here/);
    await t.shot("goes-on");
    await page.keyboard.press("Control+n");
    await open.click();
    await page.getByRole("option", { name: /Already in Styr/ }).click();
    await page.getByRole("heading", { name: "Go on with it" }).waitFor();
    assert.equal((await t.threads()).length, 1);
  }],
  "a choice can be undone, and belongs to its folder": [{ width: 1200, height: 800 }, 3, async t => {
    const { page, box } = t;
    await page.getByRole("button", { name: carryOn }).click();
    await page.getByRole("option").first().click();
    await page.getByRole("button", { name: "Start a new conversation instead" }).click();
    await box.fill("Something new");
    await box.press("Enter");
    await page.locator("main .row.turn").waitFor();
    assert.ok((await t.threads())[0].session.startsWith("fake-"));
  }],
  "a refused start keeps the words": [{ width: 1200, height: 800 }, 1, async t => {
    const { page, box } = t;
    t.openElsewhere(id(0));
    await page.getByRole("button", { name: carryOn }).click();
    await page.getByRole("option").first().click();
    await box.fill("Do not lose me");
    await box.press("Enter");
    await page.getByText("open in a terminal").waitFor();
    assert.equal(await box.inputValue(), "Do not lose me");
    assert.equal((await t.threads()).length, 0);
  }],
  "without conversations nothing is offered": [{ width: 1200, height: 800 }, 0, async t => {
    await sleep(500);
    assert.equal(await t.page.getByRole("button", { name: carryOn }).count(), 0);
  }],
  "a thread goes to the terminal and back with the keyboard only": [{ width: 1200, height: 800 }, 0, async t => {
    const { page, box } = t;
    await box.fill("Begin here");
    await box.press("Enter");
    await page.locator("main .row.turn").waitFor();
    const button = page.getByRole("button", { name: "Continue in a terminal" });
    await button.focus();
    await page.keyboard.press("Enter");
    await page.getByRole("button", { name: /^Copy for/ }).first().waitFor();
    await until("the first command has the focus", () => page.evaluate(() => /^Copy for/.test(document.activeElement.textContent)));
    await page.keyboard.press("Enter");
    await page.getByText(/^Copied for/).waitFor();
    const [{ session, cwd }] = await t.threads();
    const copied = await page.evaluate(() => navigator.clipboard.readText());
    assert.ok(copied.includes(session) && copied.includes(path.basename(cwd).split("'")[0]), copied);
    await t.shot("command");
    await page.keyboard.press("Escape");
    assert.ok(await button.evaluate(el => el === document.activeElement), "the focus goes back");
    t.openElsewhere(session);
    await box.fill("Still open there");
    await box.press("Enter");
    await page.getByText(/open in a terminal\. Close it/).first().waitFor();
    await t.shot("still-open");
    t.openElsewhere(null);
    // Claude Code can save its own last words this long after a turn, so nothing newer counts before that.
    await sleep(1200);
    t.write(session, "Typed in the terminal", new Date());
    await page.getByRole("button", { name: "Try again" }).click();
    await page.getByText(/newer messages than Styr has followed/).waitFor();
    await until("both turns", async () => await page.locator("main .row.turn").count() === 2);
    assert.ok(!(await page.locator("main").innerText()).includes("Typed in the terminal"));
    await t.shot("back");
  }],
  "when Styr cannot check, the user decides": [{ width: 340, height: 700 }, 0, async t => {
    const { page, box } = t;
    await box.fill("Begin here");
    await box.press("Enter");
    await page.locator("main .row.turn").waitFor();
    await page.getByRole("button", { name: "Continue in a terminal" }).click();
    await page.getByRole("button", { name: /^Copy for/ }).first().waitFor();
    await page.keyboard.press("Escape");
    t.unreadable();
    await box.fill("Nobody can tell");
    await box.press("Enter");
    await page.getByText(/could not check/).first().waitFor();
    await t.shot("unchecked");
    const yes = page.getByRole("button", { name: "I closed it, send" });
    await yes.focus();
    await page.keyboard.press("Enter");
    await until("both turns", async () => await page.locator("main .row.turn").count() === 2);
    assert.equal(await yes.count(), 0);
  }],
  "an agent on another computer that stays is let go of only when the user says so": [{ width: 340, height: 700 }, 0, async t => {
    const { page, box } = t;
    await box.fill("Begin here");
    await box.press("Enter");
    await page.locator("main .row.turn").waitFor();
    // Only the answers are made up. The server's own are tried in server/tests/ssh_disconnect.rs.
    const asked = [];
    const stays = async route => {
      const body = route.request().postDataJSON();
      asked.push(body.closed);
      if (body.closed) return route.continue();
      await route.fulfill({ status: 400, json: { error: "The agent on the other computer has not ended yet.", unchecked: "agent" } });
    };
    await page.route("**/terminal", stays);
    await page.route("**/send", stays);
    await page.getByRole("button", { name: "Continue in a terminal" }).click();
    await page.getByText(/has not ended yet/).waitFor();
    const again = page.getByRole("button", { name: "Try again" });
    await until("the harmless choice has the focus", () => again.evaluate(el => el === document.activeElement));
    await t.shot("agent-stays");
    await page.keyboard.press("Enter");
    await until("asked again", () => asked.length === 2);
    await page.getByRole("button", { name: "It has ended, show the command" }).click();
    await page.getByRole("button", { name: /^Copy for/ }).first().waitFor();
    await page.keyboard.press("Escape");
    await box.fill("Go on");
    await box.press("Enter");
    await page.getByRole("button", { name: "It has ended, send" }).click();
    await until("both turns", async () => await page.locator("main .row.turn").count() === 2);
    assert.deepEqual(asked, [undefined, undefined, true, undefined, true]);
  }],
  "background work can be stopped to go to the terminal": [{ width: 1200, height: 800 }, 0, async t => {
    const { page, box } = t;
    await box.fill("bakgrund");
    await box.press("Enter");
    const stop = page.getByRole("button", { name: "Stop background work" });
    await stop.waitFor();
    await page.getByRole("button", { name: "Continue in a terminal" }).click();
    await page.getByText(/still runs in the background/).waitFor();
    await t.shot("background");
    await page.getByRole("button", { name: "Close", exact: true }).click();
    await stop.focus();
    await page.keyboard.press("Enter");
    await page.getByText(/You stopped what the agent had left running/).waitFor();
    assert.equal(await stop.count(), 0);
    await page.getByRole("button", { name: "Continue in a terminal" }).click();
    await page.getByRole("button", { name: /^Copy for/ }).first().waitFor();
  }],
  "narrow: everything fits": [{ width: 340, height: 700 }, 60, async t => {
    const { page, box } = t;
    const fits = async what => assert.ok(await page.evaluate(() => {
      const wide = [...document.querySelectorAll("main *")].filter(el => el.getClientRects().length && el.getBoundingClientRect().right > innerWidth + 1);
      return !wide.some(el => !el.closest(".about, .name, h1, .meta"));
    }), `${what} is wider than the window`);
    await page.getByRole("button", { name: carryOn }).click();
    await page.getByRole("option").nth(3).waitFor();
    await fits("the list");
    await t.shot("narrow-list");
    await page.getByRole("option").first().click();
    await fits("the choice");
    await t.shot("narrow-chosen");
    await box.fill("Go on");
    await box.press("Enter");
    await page.locator("main .row.turn").waitFor();
    await page.getByRole("button", { name: "Continue in a terminal" }).click();
    await page.getByRole("button", { name: /^Copy for/ }).first().waitFor();
    await fits("the command");
    await t.shot("narrow-command");
  }],
};

async function run(browser, name) {
  const [viewport, count, steps] = cases[name];
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-terminal-"));
  const cwd = path.join(fs.realpathSync(home), "Åsa's project");
  fs.mkdirSync(cwd);
  const place = path.join(home, ".claude", "projects", cwd.replace(/[^a-zA-Z0-9]/g, "-"));
  fs.mkdirSync(place, { recursive: true });
  const write = (conversation, words, at) => {
    const file = path.join(place, conversation + ".jsonl");
    const entry = { type: "user", cwd, entrypoint: "cli", timestamp: at.toISOString(), message: { role: "user", content: words } };
    fs.appendFileSync(file, JSON.stringify(entry) + "\n");
    fs.utimesSync(file, at, at);
  };
  const words = [LONG, "Why does the \"Pay\" button jump?", "Översätt fakturan till svenska"];
  for (let n = 0; n < count; n++) write(id(n), words[n] ?? `Task number ${n}`, new Date(Date.now() - (n + 1) * 3_600_000 * 7));
  const agents = path.join(home, "agents.json");
  const env = { ...process.env, HOME: home, USERPROFILE: home, STYR_HOME: path.join(home, "styr"), STYR_PORT: "0", STYR_DEV_ORIGIN: origin,
    STYR_CLAUDE: fake, FAKE_PACE: "1", FAKE_AGENTS: agents };
  delete env.CLAUDE_CONFIG_DIR;
  delete env.CLAUDE_CODE_PROJECT_DIR_NAME;
  const child = spawn(path.join(path.dirname(fake), "styrd"), [], { stdio: "ignore", env });
  const exited = new Promise(resolve => { child.once("exit", resolve); child.once("error", resolve); });
  let context, failed;
  try {
    const read = file => fs.existsSync(path.join(home, "styr", file)) && fs.readFileSync(path.join(home, "styr", file), "utf8").trim();
    const port = await until("styrd starts", () => read("port")), token = read("token");
    const api = (url, body) => fetch(`http://127.0.0.1:${port}/api/${url}`, { method: body ? "POST" : "GET",
      headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: body && JSON.stringify(body) });
    assert.equal((await api("trust", { cwd })).status, 200);
    context = await browser.newContext({ viewport, permissions: ["clipboard-read", "clipboard-write"], deviceScaleFactor: SHOTS ? 2 : 1 });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    await page.addInitScript(folder => { localStorage.folder = folder; }, cwd);
    await page.goto(`${origin}/#port=${port}&token=${token}`);
    await page.getByRole("button", { name: "Choose folder" }).waitFor();
    await sleep(300);
    await steps({ page, write, box: page.locator("main .composer textarea"),
      threads: async () => (await (await api("state")).json()).threads,
      openElsewhere: sessionId => fs.writeFileSync(agents, JSON.stringify(sessionId ? [{ pid: 1, kind: "interactive", sessionId }] : [])),
      unreadable: () => fs.writeFileSync(agents, "not a list"),
      shot: file => SHOTS && page.screenshot({ path: path.join(SHOTS, file + ".png") }) });
  } catch (e) { failed = `${name}: ${e.message.split("\n").slice(0, 4).join(" ")}`; }
  finally {
    await context?.close();
    child.kill();
    await exited;
    fs.rmSync(home, { recursive: true, force: true });
  }
  console.log(failed ? "FAIL " + failed : "ok   " + name);
  return failed;
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const server = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  let browser;
  try {
    await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
    origin = "http://127.0.0.1:" + server.address().port;
    browser = await chromium.launch(process.env.CHROME ? { executablePath: process.env.CHROME } : { channel: "chrome" });
    console.log("Chrome", browser.version());
    const left = process.argv.length > 2 ? process.argv.slice(2) : Object.keys(cases);
    for (const name of left) assert.ok(cases[name], "Unknown case: " + name);
    const failed = await Promise.all(left.map(name => run(browser, name)));
    assert.equal(failed.filter(Boolean).length, 0, "\n" + failed.filter(Boolean).join("\n"));
  } finally {
    await browser?.close();
    server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
  }
})().catch(e => { console.error(e.message); process.exitCode = 1; });
