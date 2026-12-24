// What an agent leaves running when its turn is done shows above the message box and in the list, and Stop there ends it.
// Escape does not, since it is for the agent. Archiving says what it will stop before it does.
// Runs the built window in Chrome against a private loopback styrd and fake_claude, with scratch data only.
// Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH. APP_DIST picks another built window, SHOTS a
// folder for pictures and CHROME another browser.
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

async function until(what, get, ok = Boolean) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (ok(got)) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

async function check(browser, { windowOrigin, origin, token, api }, home) {
  const cwd = fs.mkdtempSync(path.join(home, "project-"));
  await api("trust", { cwd });
  const begin = text => api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() });
  const thread = async id => (await api("state")).threads.find(t => t.id === id);
  const page = await browser.newPage({ viewport: { width: 1000, height: 700 }, deviceScaleFactor: process.env.SHOTS ? 2 : 1 });
  page.setDefaultTimeout(8000);
  const shot = name => process.env.SHOTS && page.screenshot({ path: path.join(process.env.SHOTS, name + ".png") });

  const { id } = await begin("background: npm run dev,ambient,Review the tests");
  await until("both run", () => thread(id), t => t.state === "idle" && t.background?.length === 2);
  await page.goto(`${windowOrigin}/#port=${new URL(origin).port}&token=${token}`);
  const row = page.locator("nav button.thread");
  await row.click();
  const bar = page.locator(".now");
  await bar.filter({ hasText: "2 running in the background: npm run dev, Review the tests" }).waitFor();
  await page.getByPlaceholder("Message the agent").waitFor();
  await until("it is read", () => row.innerText(), text => text.includes("running in the background"));
  assert.equal(await row.locator(".signal.working").count(), 1, "the list says that it rests");
  await shot("background");

  await page.getByPlaceholder("Message the agent").focus();
  await page.keyboard.press("Escape");
  await sleep(300);
  assert.equal((await thread(id)).background.length, 2, "Escape stopped it");

  const archive = page.locator("header button.quiet");
  await archive.click();
  await page.getByText("This stops what runs in the background.").waitFor();
  assert.equal((await thread(id)).archived, false, "archived without asking");
  await shot("background-archive");
  await page.getByPlaceholder("Message the agent").focus();

  await page.getByRole("button", { name: "Stop background work" }).click();
  await bar.waitFor({ state: "detached" });
  assert.equal((await thread(id)).background, undefined);
  assert.equal(await row.locator(".signal.working").count(), 0);

  // A double click on "Stop agent" ends the turn. What then takes its place under the pointer must not count as the target.
  await api(`threads/${id}/send`, { text: "background: npm run dev", images: [], uuid: crypto.randomUUID() });
  await bar.filter({ hasText: "Running in the background: npm run dev" }).waitFor();
  await api(`threads/${id}/send`, { text: "långsamt", images: [], uuid: crypto.randomUUID() });
  const agent = page.getByRole("button", { name: "Stop agent" });
  await agent.waitFor();
  const at = await agent.boundingBox();
  await page.mouse.click(at.x + at.width - 12, at.y + at.height / 2);
  await page.getByRole("button", { name: "Stop background work" }).waitFor();
  await page.mouse.click(at.x + at.width - 12, at.y + at.height / 2);
  await sleep(700);
  assert.deepEqual((await thread(id)).background, ["npm run dev"], "a double click stopped more than the agent");
  await page.mouse.click(at.x + at.width - 12, at.y + at.height / 2);
  await bar.waitFor({ state: "detached" });

  // One that does not stop at once.
  await api(`threads/${id}/send`, { text: "background: stuck", images: [], uuid: crypto.randomUUID() });
  await bar.filter({ hasText: "Running in the background: stuck" }).waitFor();
  const stop = page.getByRole("button", { name: "Stop background work" });
  await sleep(700);
  await stop.click();
  await bar.filter({ hasText: "Stopping" }).waitFor();
  assert.equal(await stop.isDisabled(), true);
  await shot("background-stopping");
  await page.close();
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-background-"));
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
    const windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
    child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true, env: { ...process.env, HOME: home, USERPROFILE: home,
      STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "1" } });
    exited = new Promise((resolve, reject) => { child.once("exit", resolve); child.once("error", reject); });
    exited.catch(() => {});
    await until("styrd starts", () => fs.existsSync(path.join(home, "port")));
    const read = file => fs.readFileSync(path.join(home, file), "utf8").trim();
    const origin = "http://127.0.0.1:" + read("port"), token = read("token");
    api = async (url, data) => {
      const r = await fetch(origin + "/api/" + url, { method: data ? "POST" : "GET",
        headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
      assert.equal(r.status, 200, url.replace(/[0-9a-f-]{20,}/g, "id"));
      return r.json();
    };
    browser = await chromium.launch(process.env.CHROME ? { executablePath: process.env.CHROME } : { channel: "chrome" });
    console.log("Chrome", browser.version());
    await check(browser, { windowOrigin, origin, token, api }, home);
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
  require("./probe-result.cjs")("background", "chrome");
})().catch(e => { console.error(e.message); process.exitCode = 1; });
