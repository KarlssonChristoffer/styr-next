// A thread that the usage limit stops, as the user meets it: with the keyboard only, in two windows, in a narrow one and over a hard kill.
// Runs the built window in Chrome against a private loopback styrd and fake_claude, with scratch data only. Needs `cargo build -p styrd`,
// the built app and playwright-core on NODE_PATH. A folder as the only argument gets pictures of each step.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { DatabaseSync } = require("node:sqlite");
const { setTimeout: sleep } = require("node:timers/promises");

const target = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const dist = path.resolve("app/dist");
const pictures = process.argv[2];

async function until(what, get) {
  for (let i = 0; i < 300; i++) {
    const got = await get();
    if (got) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-limit-"));
  const cwd = path.join(home, "project"), limit = path.join(cwd, "limit"), receipts = path.join(home, "receipts");
  fs.mkdirSync(cwd);
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  let browser, child, exited;
  const styrd = async origin => {
    fs.rmSync(path.join(home, "port"), { force: true });
    child = spawn(path.join(target, "styrd"), [], { stdio: ["ignore", "ignore", "inherit"], env: { ...process.env, HOME: home, STYR_HOME: home, STYR_PORT: "0",
      STYR_DEV_ORIGIN: origin, STYR_CLAUDE: path.join(target, "fake_claude"), FAKE_PACE: "1", FAKE_RECEIPTS: receipts } });
    exited = new Promise(resolve => child.once("exit", resolve));
    await until("styrd starts", () => fs.existsSync(path.join(home, "port")) && fs.readFileSync(path.join(home, "port"), "utf8"));
    const [port, token] = ["port", "token"].map(file => fs.readFileSync(path.join(home, file), "utf8").trim());
    const api = (url, data) => fetch(`http://127.0.0.1:${port}/api/${url}`, { method: data ? "POST" : "GET",
      headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: data && JSON.stringify(data) }).then(r => r.json());
    return { api, url: `${origin}/#port=${port}&token=${token}` };
  };
  try {
    await new Promise(resolve => windowServer.listen(0, "127.0.0.1", resolve));
    const origin = "http://127.0.0.1:" + windowServer.address().port;
    let { api, url } = await styrd(origin);
    await api("trust", { cwd });
    const begin = async (text, info) => {
      fs.writeFileSync(limit, JSON.stringify(info));
      const { id } = await api("threads", { cwd, text, uuid: crypto.randomUUID() });
      // Its agent reads the file, so the next one has to wait.
      await until("the limit stops it", async () => (await api("state")).threads.some(t => t.id === id && t.limit));
      return id;
    };
    browser = await chromium.launch({ channel: "chrome" });
    const context = await browser.newContext({ viewport: { width: 1200, height: 800 }, deviceScaleFactor: 2, timezoneId: "Europe/Stockholm" });
    const errors = [];
    const open = async (thread, page) => {
      if (!page) {
        page = await context.newPage();
        page.setDefaultTimeout(8000);
        page.on("pageerror", e => errors.push(e.message));
      }
      await page.goto("about:blank");
      await page.goto(url);
      await page.locator("nav button.thread", { hasText: thread }).click();
      return page;
    };
    const shot = (page, name) => pictures && page.screenshot({ path: path.join(pictures, name + ".png") });
    const bar = page => page.locator(".foot .limit");
    const button = page => bar(page).getByRole("button");
    const says = (page, text) => until(text, async () => (await bar(page).innerText().catch(() => "")).includes(text));

    // Never a guess at the time, and only a button to try again. The same when it costs extra.
    const hour = Math.floor(Date.now() / 1000) + 3600;
    await begin("No time", { status: "rejected", rateLimitType: "seven_day" });
    await begin("Costs extra", { status: "rejected", rateLimitType: "five_hour", resetsAt: hour, overageStatus: "allowed" });
    await begin("In three days", { status: "rejected", rateLimitType: "seven_day", resetsAt: hour + 3 * 86400 });
    const id = await begin("Build the page", { status: "rejected", rateLimitType: "five_hour", resetsAt: hour });
    const one = await open("No time");
    await says(one, "did not say when it opens");
    assert.equal(await button(one).innerText(), "Try again");
    assert.equal(await one.getByRole("button", { name: "Try again" }).count(), 1, "one way to try again, not two");
    await shot(one, "1-no-time");
    await open("Costs extra", one);
    await says(one, "may use paid extra usage");
    assert.equal(await button(one).innerText(), "Try again");
    await open("In three days", one);
    const day = new Date((hour + 3 * 86400) * 1000).toLocaleDateString("en-GB", { weekday: "long", timeZone: "Europe/Stockholm" });
    await says(one, `It opens ${day} `);

    // The keyboard only: from the message box to the button, and it stays there when the button changes its meaning.
    await open("Build the page", one);
    await says(one, "It opens ");
    await shot(one, "2-reached");
    const box = one.locator("main .composer textarea");
    await box.focus();
    for (let i = 0; i < 4 && !await button(one).evaluate(el => el === document.activeElement); i++) await one.keyboard.press("Shift+Tab");
    assert.equal(await button(one).evaluate(el => el === document.activeElement), true, "the button is next to the message box");
    await one.keyboard.down("Enter");
    await one.keyboard.down("Enter"); // Held, it must not take the choice back.
    await one.keyboard.up("Enter");
    await says(one, "Styr will continue this thread");
    await sleep(300);
    assert.equal(await button(one).innerText(), "Stop waiting");
    assert.equal(await button(one).evaluate(el => el === document.activeElement), true, "the keyboard lost its place");

    const two = await open("Build the page");
    await says(two, "Styr will continue this thread");
    await box.focus();
    for (const text of ["First this", "Then that"]) {
      await one.keyboard.type(text);
      await one.keyboard.press("Enter");
      await two.locator("main .row.mine", { hasText: text }).getByText("Will be sent when the usage limit opens").waitFor();
    }
    assert.equal(await one.getByRole("button", { name: "Send now" }).count(), 0);
    await shot(one, "3-waiting");
    // The other window takes it back, with a double click, and then this one chooses again.
    await button(two).dblclick();
    await says(one, "It opens ");
    await sleep(300);
    assert.equal(await button(two).innerText(), "Continue when it opens", "the second click undid the first");
    assert.equal(await one.getByRole("button", { name: "Send now" }).count(), 2);
    await button(one).click();
    await says(two, "Styr will continue this thread");
    // Put away, it would not go on. That is said first.
    await two.getByRole("button", { name: "Archive", exact: true }).click();
    await two.getByText("Styr will not continue this thread").waitFor();

    for (const [width, height] of [[700, 700], [480, 640], [360, 400]]) {
      await one.setViewportSize({ width, height });
      await sleep(200);
      const [edge, inner] = await Promise.all([one.evaluate(() => [document.documentElement.scrollWidth, innerWidth]), button(one).boundingBox()]);
      assert.ok(edge[0] <= edge[1] && inner.x >= 0 && inner.x + inner.width <= width && inner.y + inner.height <= height, `cut off at ${width} by ${height}`);
      await shot(one, `4-narrow-${width}`);
    }
    await one.setViewportSize({ width: 1200, height: 800 });

    // A hard kill, and the time goes past while nothing runs.
    child.kill("SIGKILL");
    await exited;
    const db = new DatabaseSync(path.join(home, "styr.db"));
    db.prepare("UPDATE threads SET data = json_set(data, '$.limit.at', ?) WHERE id = ?").run(BigInt(Date.now() - 3600_000), id);
    db.close();
    fs.rmSync(limit);
    ({ api, url } = await styrd(origin));
    await open("Build the page", one);
    await until("it goes on", async () => (await api("state")).threads.some(t => t.id === id && t.state === "idle" && !t.limit && !t.unsent));
    await one.getByText("so Styr continued this thread as you chose").waitFor();
    await until("the bar goes", async () => await bar(one).count() === 0);
    const { items } = await api("threads/" + id);
    assert.deepEqual(items.filter(i => i.kind === "user").map(i => [i.text, i.status]),
      ["Build the page", "Continue where you left off.", "First this", "Then that"].map(text => [text, "read"]));
    const heard = fs.readFileSync(receipts, "utf8");
    for (const text of ["Continue where you left off.", "First this", "Then that"]) assert.equal(heard.split(text).length, 2, text + " once");
    await shot(one, "5-continued");
    assert.deepEqual(errors, []);
    console.log("ok");
  } finally {
    await browser?.close();
    child?.kill();
    await exited;
    windowServer.closeAllConnections();
    await new Promise(resolve => windowServer.close(resolve));
    fs.rmSync(home, { recursive: true, force: true });
  }
})().catch(e => { console.error(e.message); process.exitCode = 1; });
