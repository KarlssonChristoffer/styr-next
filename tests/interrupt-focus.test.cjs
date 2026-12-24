// "Interrupt and send" is one command for every waiting message. Another message joining the queue must not take
// keyboard focus from it: Enter or Space has to work on the control that was focused, without focusing it again.
// Runs the built window in Chrome against a private loopback styrd and fake_claude, with scratch data only.
// Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH. APP_DIST picks another built window.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const dist = path.resolve(process.env.APP_DIST || "app/dist");
let windowOrigin;
const command = "Interrupt and send";

async function until(what, get, ok) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (ok(got)) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

const cases = [
  { name: "one queued message, Enter", key: "Enter" },
  { name: "B queued from another client, Enter", key: "Enter", second: "client" },
  { name: "B queued from another client, Space", key: "Space", second: "client" },
  { name: "B sent here and acknowledged late, Enter", key: "Enter", second: "window" },
  { name: "Take back on A after B is queued, Enter", key: "Enter", second: "client", control: "Take back" },
];

async function run(browser, { origin, token, api }, cwd, { name, key, second, control = command }) {
  const failed = [];
  const check = (what, got, want) => {
    try { assert.deepEqual(got, want); }
    catch { failed.push(`${name}: ${what}: ${JSON.stringify(got)}, expected ${JSON.stringify(want)}`); }
  };
  const context = await browser.newContext();
  try {
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const { id } = await api("threads", { cwd, text: "långsamt", images: [], uuid: crypto.randomUUID() });
    const users = async () => (await api("threads/" + id)).items.filter(i => i.kind === "user");
    const status = async text => (await users()).find(i => i.text === text)?.status;
    const acts = [];
    let release;
    page.on("request", r => {
      const what = new URL(r.url()).pathname.match(/\/(stop|withdraw)$/)?.[1];
      if (what && r.method() === "POST") acts.push([what, r.postDataJSON()]);
    });
    await page.route("**/send", async route => {
      if (route.request().postDataJSON()?.text === "Beta") await new Promise(done => { release = done; });
      await route.continue();
    });
    await page.addInitScript(id => { localStorage.open = id; }, id);
    await page.goto(`${windowOrigin}/#port=${new URL(origin).port}&token=${token}`);
    const box = page.locator("main .composer textarea");
    await box.fill("Alpha");
    await box.press("Enter");
    const row = text => page.locator("main .view .row.mine").filter({ hasText: text });
    await row("Alpha").getByRole("button", { name: command }).waitFor();
    if (second === "window") {
      await box.fill("Beta");
      await box.press("Enter");
      await until("Beta on its way", () => release, Boolean);
    }
    const focus = () => page.evaluate(() => {
      const el = document.activeElement;
      return el.matches("button") ? el.innerText.trim() : el.tagName;
    });
    // Reach the control as a keyboard user does.
    for (let i = 0; i < 40 && await focus() !== control; i++) await page.keyboard.press("Shift+Tab");
    assert.equal(await focus(), control, `${name}: the control can be reached with Tab`);

    if (second === "client") await api(`threads/${id}/send`, { text: "Beta", images: [], uuid: crypto.randomUUID() });
    if (second === "window") release();
    if (second) await page.getByText("2 messages queued", { exact: false }).waitFor();
    // Let a repair that runs after the update finish.
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    check("queue-wide controls", await page.getByRole("button", { name: command }).count(), 1);
    check("focus before the key", await focus(), control);

    // Press on whatever has focus now. Never focus the replacement here.
    await page.keyboard.press(key);
    if (control === "Take back") {
      await until("Alpha is taken back", () => status("Alpha"), s => s === undefined);
      check("only Alpha is taken back", acts.map(([what]) => what), ["withdraw"]);
      check("Beta still waits", await status("Beta"), "queued");
      return failed;
    }
    const sent = second ? ["Alpha", "Beta"] : ["Alpha"];
    await until("the key is acted on", () => acts.length, n => n > 0).catch(() => {});
    check("requests", acts, [["stop", { read: true }]]);
    if (acts.length) {
      await until("everything is read", users, all => sent.every(t => all.some(i => i.text === t && i.status === "read")));
      check("reading order", (await users()).slice(1).map(i => i.text), sent);
      check("requests afterwards", acts.length, 1);
    }
    return failed;
  } finally { await context.close(); }
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-interrupt-focus-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  let child, exited, browser, api;
  try {
    await new Promise(resolve => windowServer.listen(0, "127.0.0.1", resolve));
    windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
    child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true, env: { ...process.env, HOME: home, USERPROFILE: home,
      STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "1" } });
    exited = new Promise((resolve, reject) => { child.once("exit", resolve); child.once("error", reject); });
    exited.catch(() => {});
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
    browser = await chromium.launch({ channel: "chrome" });
    console.log("Chrome", browser.version());
    const results = await Promise.allSettled(cases.map(c => run(browser, { origin, token, api }, cwd, c)));
    const failed = results.flatMap((r, i) => {
      const errors = r.status === "fulfilled" ? r.value : [`${cases[i].name}: ${r.reason.message}`];
      console.log(errors.length ? "FAIL" : "ok  ", cases[i].name);
      return errors;
    });
    assert.equal(failed.length, 0, "\n" + failed.join("\n"));
  } finally {
    await browser?.close();
    if (api) await api("quit", {}).catch(() => {});
    if (child?.pid) {
      if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
      await exited;
    }
    windowServer.closeAllConnections();
    await new Promise(resolve => windowServer.close(resolve));
    fs.rmSync(home, { recursive: true, force: true });
  }
  require("./probe-result.cjs")("interrupt-focus", "chrome");
})().catch(e => { console.error(e.message); process.exitCode = 1; });
