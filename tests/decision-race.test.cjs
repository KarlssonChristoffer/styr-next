// A decision can be open on the server before the window hears of it. "Interrupt and send" pressed in between was never
// about that decision, so it must not deny it. Stop agent, and an interruption chosen with the decision in sight, still do.
// Runs the built window in Chrome against a private loopback styrd and fake_claude for each case, with scratch data only.
// The server's messages are held at the browser's socket, never by a timer, and what happened is read from the database.
// Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH. APP_DIST picks another built window.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { DatabaseSync } = require("node:sqlite");
const { setTimeout: sleep } = require("node:timers/promises");

const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const dist = path.resolve(process.env.APP_DIST || "app/dist");
const command = "Interrupt and send";
let windowOrigin;

async function until(what, get, ok) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (ok(got)) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

const untouched = { decision: "open", messages: { Alpha: "queued", Beta: "queued" }, turns: [], agent: [] };
const interrupted = { decision: "denied", messages: { Alpha: "read", Beta: "read" }, turns: ["interrupted", "done", "done"],
  agent: ["Du skrev: Alpha", "Du skrev: Beta"] };
const stopped = { decision: "denied", messages: { Alpha: "failed", Beta: "failed" }, turns: ["stopped"], agent: [] };

const old = "an older window's request";
const cases = {
  // The window cannot know yet. Nothing may happen to the decision, the queue or the agent.
  "Enter before the window hears of the decision": { late: true, act: t => t.page.keyboard.press("Enter"), want: untouched },
  "Space before the window hears of the decision": { late: true, act: t => t.page.keyboard.press("Space"), want: untouched },
  "a click before the window hears of the decision": { late: true, act: t => t.button.click(), want: untouched },
  // Stop agent is about everything the agent does, whether the window has heard of it or not.
  "Stop agent before the window hears of the decision": { late: true, act: t => t.page.getByRole("button", { name: "Stop agent" }).click(), want: stopped },
  "Stop agent with the decision in sight": { act: t => t.page.getByRole("button", { name: "Stop agent" }).click(), want: stopped },
  "a click on Interrupt and send with the decision in sight": { act: t => t.button.click(), want: interrupted },
  // An installed window that says nothing about decisions keeps working as before.
  [old]: { late: true, act: t => t.api(`threads/${t.id}/stop`, { read: true }), want: interrupted },
};

async function run(browser, name) {
  const { late, act, want } = cases[name];
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-decision-race-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
  const failed = [];
  const check = (what, got, wanted) => {
    try { assert.deepEqual(got, wanted); }
    catch { failed.push(`${name}: ${what}: ${JSON.stringify(got)}, expected ${JSON.stringify(wanted)}`); }
  };
  const child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true, env: { ...process.env, HOME: home, USERPROFILE: home,
    STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "1" } });
  const exited = new Promise(resolve => { child.once("exit", resolve); child.once("error", resolve); });
  let api, context, db;
  try {
    await until("styrd starts", () => fs.existsSync(path.join(home, "port")), Boolean);
    const read = file => fs.readFileSync(path.join(home, file), "utf8").trim();
    const origin = "http://127.0.0.1:" + read("port"), token = read("token");
    api = async (url, data) => {
      const r = await fetch(origin + "/api/" + url, { method: data ? "POST" : "GET",
        headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
      assert.equal(r.status, 200, url.replace(/[0-9a-f-]{20,}/g, "id"));
      return r.json();
    };
    await api("trust", { cwd });
    const { id } = await api("threads", { cwd, text: "shared tool: +echo hi;@decide;?echo hi", images: [], uuid: crypto.randomUUID() });
    db = new DatabaseSync(path.join(home, "styr.db"), { readOnly: true });
    // What is on disk: the decision, the queue, how each turn ended and what the agent said.
    const seen = () => {
      const items = db.prepare("SELECT data FROM items WHERE thread = ? ORDER BY id").all(id).map(r => JSON.parse(r.data));
      return {
        decision: items.find(i => i.kind === "ask")?.status,
        messages: Object.fromEntries(items.filter(i => i.kind === "user").slice(1).map(i => [i.text, i.status])),
        turns: items.filter(i => i.kind === "turn").map(i => i.result),
        agent: items.filter(i => i.kind === "text").map(i => i.text),
      };
    };

    context = await browser.newContext({ viewport: { width: 1000, height: 700 } });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    let holding = false, heard;
    const held = [];
    await page.routeWebSocket("**/ws", ws => {
      const server = ws.connectToServer();
      ws.onMessage(m => server.send(m));
      // In order and complete, only later.
      server.onMessage(m => holding ? held.push(m) : ws.send(m));
      heard = () => { holding = false; for (const m of held.splice(0)) ws.send(m); };
    });
    const posts = [];
    page.on("response", async r => {
      if (r.request().method() === "POST") posts.push([new URL(r.url()).pathname.split("/").pop(), r.status()]);
    });
    await page.addInitScript(id => { localStorage.open = id; }, id);
    await page.goto(`${windowOrigin}/#port=${new URL(origin).port}&token=${token}`);
    const button = page.getByRole("button", { name: command }), deny = page.getByRole("button", { name: /^Deny/ });
    const queue = async text => {
      await api(`threads/${id}/send`, { text, images: [], uuid: crypto.randomUUID() });
      await page.locator("main .view .row.mine").filter({ hasText: text }).getByRole("button", { name: command }).waitFor();
    };
    const focused = () => page.evaluate(() => document.activeElement.innerText?.trim());
    await queue("Alpha");
    for (let i = 0; i < 40 && await focused() !== command; i++) await page.keyboard.press("Shift+Tab");
    await queue("Beta");
    await until("focus follows to Beta", focused, f => f === command);

    holding = !!late;
    fs.writeFileSync(path.join(cwd, "decide"), "");
    await until("the decision is on disk", () => seen().decision, s => s === "open");
    if (late) {
      await until("its notification is held", () => held.some(m => JSON.parse(m).item?.kind === "ask"), Boolean);
      check("the window shows no decision", await deny.count(), 0);
      check("focus", await focused(), command);
    } else await deny.waitFor();
    check("before", seen(), untouched);

    posts.length = 0;
    await act({ page, button, api, id });
    if (name !== old) await until("the server answers the request", () => posts.length, Boolean);
    // Wait for the outcome, then see that it stays. An untouched thread has nothing else to wait for.
    if (want !== untouched) await until("the outcome", seen, s => JSON.stringify(s) === JSON.stringify(want)).catch(() => {});
    await sleep(700);
    check("requests", posts.map(([what]) => what), name === old ? [] : ["stop"]);
    check("on disk", seen(), want);
    if (want === untouched && seen().decision === "open") {
      // The same agent still waits: the window now shows the question, and an answer reaches it.
      heard();
      await deny.waitFor();
      await sleep(450); // The card ignores presses meant for the one before it.
      await deny.click();
      await until("the agent goes on", seen, s => s.agent[0] === "steps done" && s.messages.Beta === "read");
      check("the first turn", seen().turns[0], "done");
    }
  } catch (e) { failed.push(`${name}: ${e.message}`); }
  finally {
    db?.close();
    await context?.close();
    if (api) await api("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
    await exited;
    fs.rmSync(home, { recursive: true, force: true });
  }
  console.log(failed.length ? "FAIL" : "ok  ", name);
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
    browser = await chromium.launch({ channel: "chrome" });
    console.log("Chrome", browser.version());
    const left = Object.keys(cases), failed = [];
    await Promise.all(Array.from({ length: 3 }, async () => {
      while (left.length) failed.push(...await run(browser, left.shift()));
    }));
    assert.equal(failed.length, 0, "\n" + failed.join("\n"));
  } finally {
    await browser?.close();
    windowServer.closeAllConnections();
    await new Promise(resolve => windowServer.close(resolve));
  }
  require("./probe-result.cjs")("decision-race", "chrome");
})().catch(e => { console.error(e.message); process.exitCode = 1; });
