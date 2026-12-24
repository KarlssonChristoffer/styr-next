// "Interrupt and send" is one command for every waiting message. Another message joining the queue must not take
// keyboard focus from it: Enter or Space has to work on the control that was focused, without focusing it again.
// Focus must not follow into another turn, thread or decision, or be taken from where the user went.
// Runs the built window against a private loopback styrd and fake_claude, with scratch data only.
// Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH. APP_DIST picks another built window.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");
const { engines, launch, port } = require("./setup.cjs");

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

const pages = { width: 1000, height: 700 };
const long = "Beta\n" + "More to read\n".repeat(40);

/** One thread in its own folder, with Alpha queued and `control` on it reached as a keyboard user does. */
async function start(browser, server, home, { first = "långsamt", alpha = "Alpha", control = command, viewport = pages, before, fromClient = false } = {}) {
  const { origin, token, api } = server;
  const cwd = fs.mkdtempSync(path.join(home, "project-"));
  await api("trust", { cwd });
  const { id } = await api("threads", { cwd, text: first, images: [], uuid: crypto.randomUUID() });
  const context = await browser.newContext({ viewport });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  const t = { page, context, api, cwd, id, acts: [], release: undefined };
  t.items = async () => (await api("threads/" + id)).items;
  t.users = async () => (await t.items()).filter(i => i.kind === "user");
  t.find = async text => (await t.users()).find(i => i.text === text);
  // Another client of the same server.
  t.queue = async text => {
    await api(`threads/${id}/send`, { text, images: [], uuid: crypto.randomUUID() });
    await until(`${text.slice(0, 9)} queued`, () => t.find(text), i => i?.status === "queued");
    await t.shows(text);
  };
  t.withdraw = async text => {
    await api(`threads/${id}/withdraw`, { uuid: (await t.find(text)).uuid });
    await t.row(text).waitFor({ state: "detached" });
    await t.settle();
  };
  t.row = text => page.locator("main .view .row.mine").filter({ hasText: text.trim().split("\n")[0] });
  t.button = () => page.getByRole("button", { name: command });
  // The button is on the last queued row, and a repair that runs after the update has finished.
  t.shows = async text => { await t.row(text).getByRole("button", { name: command }).waitFor(); await t.settle(); };
  t.settle = () => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
  t.focus = () => page.evaluate(() => {
    const el = document.activeElement;
    return el.matches("button") ? el.innerText.trim() : el.tagName;
  });
  t.tabTo = async name => {
    // After blur, Firefox can wrap backwards to the search field repeatedly. Walk forward
    // to the requested button or the composer, then approach earlier controls from there.
    let forward = await t.focus() === "BODY";
    for (let i = 0; i < 40 && await t.focus() !== name; i++) {
      if (await t.focus() === "TEXTAREA") forward = false;
      await page.keyboard.press(forward ? "Tab" : "Shift+Tab");
    }
    assert.equal(await t.focus(), name, "the control can be reached with Tab");
  };
  // Every action a key could cause, whoever it was meant for.
  t.quiet = async (key = "Enter") => { const n = t.acts.length; await page.keyboard.press(key); await sleep(300); return t.acts.slice(n); };
  t.visible = () => t.button().evaluate(el => {
    const a = el.getBoundingClientRect(), b = el.closest(".view").getBoundingClientRect();
    return a.top >= b.top && a.bottom <= b.bottom;
  });
  page.on("request", r => {
    const what = new URL(r.url()).pathname.match(/\/(stop|withdraw|answer|again)$/)?.[1];
    if (what && r.method() === "POST") t.acts.push([what, r.postDataJSON()]);
  });
  await page.route("**/send", async route => {
    if (route.request().postDataJSON()?.text.startsWith("Beta")) await new Promise(done => { t.release = done; });
    await route.continue();
  });
  await page.addInitScript(id => { localStorage.open = id; }, id);
  await page.goto(`${windowOrigin}/#port=${new URL(origin).port}&token=${token}`);
  t.box = page.locator("main .composer textarea");
  t.write = async text => {
    await t.box.fill(text);
    // Enter sends nothing before the thread's history has loaded.
    await until("the message can be sent", () => page.locator("main .composer .send").isEnabled(), Boolean);
    await t.box.press("Enter");
  };
  if (fromClient) await t.queue(alpha);
  else await t.write(alpha);
  await t.shows(alpha);
  if (before) await before(t);
  await t.tabTo(control);
  return t;
}
/** The request names every decision the user could see, and no other. */
const stop = (...decisions) => ["stop", { read: true, decisions }];
/** Every message is read after exactly one stop, in order. */
async function readAll(t, check, texts, ...decisions) {
  await until("the key is acted on", () => t.acts.length, n => n > 0).catch(() => {});
  check("requests", t.acts, [stop(...decisions)]);
  if (!t.acts.length) return;
  await until("everything is read", t.users, all => texts.every(x => all.some(i => i.text.trim() === x.trim() && i.status === "read")));
  check("reading order", (await t.users()).slice(1).map(i => i.text.trim()), texts.map(x => x.trim()));
  check("requests afterwards", t.acts.length, 1);
}
const sending = text => async t => { await t.write(text); await until("Beta on its way", () => t.release, Boolean); };

// The same button can survive a new decision. Exercise both orders with each key on a fresh question.
const decisionCases = {};
for (const before of [true, false]) for (const key of ["Enter", "Space"]) {
  const name = `a decision arriving ${before ? "before" : "after"} Beta stays open on ${key}`;
  decisionCases[name] = [{ first: "shared tool: +echo hi;@decide;?echo hi" }, async (t, check) => {
    if (!before) {
      await t.queue("Beta");
      check("focus before the decision", await t.focus(), command);
    }
    fs.writeFileSync(path.join(t.cwd, "decide"), "");
    const ask = async () => (await t.items()).find(i => i.kind === "ask");
    await until("the decision", ask, i => i?.status === "open");
    await t.page.getByRole("button", { name: /^Deny/ }).waitFor();
    if (before) await t.queue("Beta");
    await t.settle();
    check("focus", await t.focus(), "BODY");
    const writes = [];
    t.page.on("request", r => {
      if (r.method() === "POST") writes.push(new URL(r.url()).pathname.split("/").pop());
    });
    check("requests", await t.quiet(key), []);
    check("other actions", writes, []);
    check("composer", await t.box.inputValue(), "");
    check("decision", (await ask()).status, "open");
    for (const text of ["Alpha", "Beta"]) check(text, (await t.find(text)).status, "queued");
  }];
}

const deciding = { first: "shared tool: +echo hi;@decide;?echo hi" };
const openAsk = async t => (await t.items()).find(i => i.kind === "ask");
/** The agent asks, and the window shows it. */
async function decide(t) {
  fs.writeFileSync(path.join(t.cwd, "decide"), "");
  await until("the decision", () => openAsk(t), i => i?.status === "open");
  await t.page.getByRole("button", { name: /^Deny/ }).waitFor();
  await t.settle();
}
/** Every write the window makes, also those no key should cause. */
function watch(t) {
  const writes = [];
  t.page.on("request", r => { if (r.method() === "POST") writes.push(new URL(r.url()).pathname.split("/").pop()); });
  return writes;
}
async function untouched(t, check, writes) {
  await sleep(300);
  check("requests", writes, []);
  check("composer", await t.box.inputValue(), "");
  check("decision", (await openAsk(t)).status, "open");
}
for (const key of ["Enter", "Space"]) {
  decisionCases[`the user's own focus survives a decision, and only a second ${key} interrupts`] = [deciding, async (t, check) => {
    const writes = watch(t);
    await decide(t);
    check("focus", await t.focus(), command);
    for (let i = 0; i < 3; i++) await t.page.keyboard.down(key);
    await t.page.keyboard.up(key);
    await untouched(t, check, writes);
    await t.page.getByText("Press again to interrupt").waitFor();
    check("focus after one press", await t.focus(), command);
    await t.page.keyboard.press(key);
    await readAll(t, check, ["Alpha"], (await openAsk(t)).id);
    check("decision after two", (await openAsk(t)).status, "denied");
  }];
  decisionCases[`${key} interrupts at once when the button was chosen after the decision`] = [deciding, async (t, check) => {
    await t.queue("Beta");
    await decide(t);
    await t.tabTo(command);
    await t.page.keyboard.press(key);
    await readAll(t, check, ["Alpha", "Beta"], (await openAsk(t)).id);
  }];
  decisionCases[`Deny still denies with ${key} after focus was let go`] = [deciding, async (t, check) => {
    await t.queue("Beta");
    await decide(t);
    await sleep(450); // The card ignores presses meant for the one before it.
    await t.tabTo(await t.page.getByRole("button", { name: /^Deny/ }).innerText().then(x => x.trim()));
    await t.page.keyboard.press(key);
    await until("the answer", () => openAsk(t), i => i.status === "denied");
    check("requests", t.acts.map(([what]) => what), ["answer"]);
  }];
}
for (const followed of [true, false]) {
  decisionCases[`Space held while a decision arrives, focus ${followed ? "followed" : "chosen"}`] = [deciding, async (t, check) => {
    if (followed) await t.queue("Beta");
    const writes = watch(t);
    await t.page.keyboard.down("Space");
    await decide(t);
    for (let i = 0; i < 3; i++) await t.page.keyboard.down("Space");
    await t.page.keyboard.up("Space");
    await untouched(t, check, writes);
  }];
}
Object.assign(decisionCases, {
  "another client reveals a different decision while the queue button has focus": [
    { first: "kvar lov", fromClient: true },
    async (t, check) => {
      const open = async () => (await t.items()).filter(i => i.kind === "ask" && i.status === "open");
      const [first, second] = await until("two decisions", open, items => items.length === 2);
      const card = t.page.locator("main .ask");
      await card.filter({ hasText: "git fetch" }).waitFor();
      check("chosen focus", await t.focus(), command);
      await t.api(`threads/${t.id}/v1/answer`, { request: first.request, choice: "deny" });
      await card.filter({ hasText: "git push" }).waitFor();
      await t.settle();
      check("remaining decision", (await open()).map(i => i.request), [second.request]);
      const writes = watch(t);
      await t.page.keyboard.press("Enter");
      await sleep(350);
      check("first Enter", writes, []);
      check("still open", (await open()).map(i => i.request), [second.request]);
      check("Alpha", (await t.find("Alpha")).status, "queued");
    },
  ],
  ...Object.fromEntries(["Enter", "Space"].map(key => [`a held ${key} leaves a decision revealed meanwhile, and a second press denies it`, [
    { first: "kvar lov", fromClient: true },
    async (t, check) => {
      const open = async () => (await t.items()).filter(i => i.kind === "ask" && i.status === "open");
      const [first, second] = await until("two decisions", open, items => items.length === 2);
      const writes = watch(t);
      // Space acts when it is let go, after the change. Enter acts when it goes down.
      if (key === "Space") await t.page.keyboard.down(key);
      await t.api(`threads/${t.id}/v1/answer`, { request: first.request, choice: "deny" });
      await t.page.locator("main .ask").filter({ hasText: "git push" }).waitFor();
      await t.settle();
      for (let i = 0; i < 3; i++) await t.page.keyboard.down(key);
      await t.page.keyboard.up(key);
      await sleep(350);
      check("held key", writes, []);
      check("composer", await t.box.inputValue(), "");
      check("still open", (await open()).map(i => i.request), [second.request]);
      await t.page.getByText("Press again to interrupt").waitFor();
      await t.page.keyboard.press(key);
      await readAll(t, check, ["Alpha"], second.id);
      check("open after the second press", await open(), []);
    },
  ]])),
  "a decision another client makes does not turn the same key into a stop": [deciding, async (t, check) => {
    await decide(t);
    await t.box.focus();
    await t.tabTo(command);
    const { request } = await openAsk(t);
    await t.api(`threads/${t.id}/v1/answer`, { request, choice: "allow" });
    await t.page.locator("main .ask").waitFor({ state: "detached" });
    await t.settle();
    check("requests after Enter", await t.quiet(), []);
    check("decision", (await openAsk(t)).status, "allowed");
  }],
  "Esc on the button stops the agent at once": [deciding, async (t, check) => {
    await decide(t);
    await t.page.keyboard.press("Escape");
    await until("the stop", () => openAsk(t), i => i.status === "denied");
    check("requests", t.acts, [["stop", { read: false }]]);
    await until("Alpha is given back", () => t.find("Alpha"), i => i.status === "failed");
  }],
  "a mouse click interrupts a decision at once": [deciding, async (t, check) => {
    await decide(t);
    await t.button().click();
    await readAll(t, check, ["Alpha"], (await openAsk(t)).id);
  }],
  "returning to the window does not renew focus on the button": [deciding, async (t, check) => {
    const writes = watch(t);
    await decide(t);
    // What a browser sends when its window gets focus back.
    await t.page.evaluate(() => document.activeElement.dispatchEvent(new FocusEvent("focusin", { bubbles: true })));
    await t.page.keyboard.press("Enter");
    await untouched(t, check, writes);
  }],
  "a decision leaves focus in the composer": [deciding, async (t, check) => {
    await t.queue("Beta");
    await t.box.focus();
    await decide(t);
    check("focus", await t.focus(), "TEXTAREA");
    await t.page.keyboard.type("my own words");
    check("composer", await t.box.inputValue(), "my own words");
    check("requests", t.acts, []);
  }],
  "typing reaches the composer after focus was let go": [deciding, async (t, check) => {
    await t.queue("Beta");
    await decide(t);
    await t.page.keyboard.press("Space");
    await t.page.keyboard.type("no thanks");
    check("composer", await t.box.inputValue(), "no thanks");
  }],
});
const spaceIsQuiet = async (t, check) => {
  const writes = watch(t);
  check("focus", await t.focus(), "BODY");
  for (let i = 0; i < 3; i++) await t.page.keyboard.down("Space");
  await t.page.keyboard.up("Space");
  await sleep(300);
  check("requests after Space", writes, []);
  check("composer", await t.box.inputValue(), "");
};

const cases = {
  "one queued message, Enter": [{}, async (t, check) => {
    await t.page.keyboard.press("Enter");
    await readAll(t, check, ["Alpha"]);
  }],
  ...Object.fromEntries(["Enter", "Space"].map(key => [`B queued from another client, ${key}`, [{}, async (t, check) => {
    await t.queue("Beta");
    check("queue-wide controls", await t.button().count(), 1);
    check("focus", await t.focus(), command);
    await t.page.keyboard.press(key);
    await readAll(t, check, ["Alpha", "Beta"]);
  }]])),
  "B sent here and acknowledged late, Enter": [{ before: sending("Beta") }, async (t, check) => {
    t.release();
    await t.shows("Beta");
    check("focus", await t.focus(), command);
    await t.page.keyboard.press("Enter");
    await readAll(t, check, ["Alpha", "Beta"]);
  }],
  "a held Enter interrupts once": [{}, async (t, check) => {
    await t.queue("Beta");
    for (let i = 0; i < 4; i++) await t.page.keyboard.down("Enter");
    await t.page.keyboard.up("Enter");
    await readAll(t, check, ["Alpha", "Beta"]);
  }],
  "a long B sent here leaves the button in sight": [{ viewport: { width: 700, height: 480 }, before: sending(long) }, async (t, check) => {
    check("A's button in sight", await t.visible(), true);
    t.release();
    await t.shows(long);
    check("focus", await t.focus(), command);
    check("B's button in sight", await t.visible(), true);
    await t.page.keyboard.press("Enter");
    await readAll(t, check, ["Alpha", long]);
  }],
  "a long B from another client leaves the button in sight": [{ viewport: { width: 700, height: 480 } }, async (t, check) => {
    await t.queue(long);
    check("focus", await t.focus(), command);
    check("B's button in sight", await t.visible(), true);
  }],
  "a reader who scrolled away stays there": [{ alpha: "Alpha\n" + "Before\n".repeat(60), viewport: { width: 700, height: 480 } }, async (t, check) => {
    await t.page.locator("main .view").evaluate(el => { el.scrollTop = 0; });
    await t.settle();
    await t.queue("Beta");
    check("scroll position", await t.page.locator("main .view").evaluate(el => el.scrollTop), 0);
    check("focus", await t.focus(), command);
  }],
  "A withdrawn by another client leaves B's button focused": [{}, async (t, check) => {
    await t.queue("Beta");
    await t.withdraw("Alpha");
    check("focus", await t.focus(), command);
    await t.page.keyboard.press("Enter");
    await readAll(t, check, ["Beta"]);
  }],
  "B withdrawn by another client does not move focus back": [{}, async (t, check) => {
    await t.queue("Beta");
    await t.tabTo(command);
    await t.withdraw("Beta");
    check("focus", await t.focus(), "BODY");
    check("requests after Enter", await t.quiet(), []);
    check("Alpha", (await t.find("Alpha")).status, "queued");
    await spaceIsQuiet(t, check);
  }],
  "an emptied queue does not pass focus to the next message": [{}, async (t, check) => {
    await t.withdraw("Alpha");
    check("controls", await t.button().count(), 0);
    check("requests after Enter", await t.quiet(), []);
    await spaceIsQuiet(t, check);
    await t.queue("Beta");
    check("focus", await t.focus(), "BODY");
    check("requests after Enter again", await t.quiet(), []);
    check("Beta", (await t.find("Beta")).status, "queued");
  }],
  // Alpha keeps the next turn busy while Beta still waits.
  "a changed turn does not keep focus": [{ alpha: "långsamt Alpha" }, async (t, check) => {
    await t.queue("Beta");
    await t.page.keyboard.press("Enter");
    await until("the next turn", () => t.find("långsamt Alpha"), i => i?.status === "read");
    await t.page.getByText("Stopped to read your message").waitFor();
    await t.shows("Beta");
    check("focus", await t.focus(), "BODY");
    await t.queue("Gamma");
    check("focus after another message", await t.focus(), "BODY");
    await spaceIsQuiet(t, check);
    check("requests after Enter", await t.quiet(), []);
    check("requests", t.acts, [stop()]);
  }],
  "a stop on its way is not repeated on B": [{ first: "döv" }, async (t, check) => {
    await t.page.keyboard.press("Enter");
    await t.page.getByRole("button", { name: "Stop agent" }).and(t.page.locator(":disabled")).waitFor();
    await t.queue("Beta");
    check("focus", await t.focus(), "BODY");
    check("requests after Enter", await t.quiet(), []);
    check("requests", t.acts, [stop()]);
  }],
  ...decisionCases,
  "focus moved to the composer stays there": [{}, async (t, check) => {
    await t.box.focus();
    await t.queue("Beta");
    check("focus", await t.focus(), "TEXTAREA");
    check("requests", t.acts, []);
  }],
  "a click on the page gives focus up": [{}, async (t, check) => {
    await t.row("Alpha").locator("p").click();
    await t.queue("Beta");
    check("focus", await t.focus(), "BODY");
    check("requests after Enter", await t.quiet(), []);
    await t.page.keyboard.type(" as before");
    check("composer", await t.box.inputValue(), " as before");
  }],
  "another thread does not get focus": [{}, async (t, check) => {
    await t.api("threads", { cwd: t.cwd, text: "Elsewhere", images: [], uuid: crypto.randomUUID() });
    await t.page.locator("button.thread").filter({ hasText: "Elsewhere" }).click();
    await t.page.locator("main h1").filter({ hasText: "Elsewhere" }).waitFor();
    const before = await t.focus();
    await t.api(`threads/${t.id}/send`, { text: "Beta", images: [], uuid: crypto.randomUUID() });
    await until("Beta queued", () => t.find("Beta"), i => i?.status === "queued");
    await t.settle();
    check("focus", await t.focus(), before);
    check("controls", await t.button().count(), 0);
    check("requests after Enter", await t.quiet(), []);
  }],
  "Take back on A after B is queued": [{ control: "Take back" }, async (t, check) => {
    await t.queue("Beta");
    check("focus", await t.focus(), "Take back");
    await t.page.keyboard.press("Enter");
    await until("Alpha is taken back", () => t.find("Alpha"), i => i === undefined);
    check("only Alpha is taken back", t.acts.map(([what]) => what), ["withdraw"]);
    check("Beta", (await t.find("Beta")).status, "queued");
  }],
};

async function run(browser, server, home, name) {
  const failed = [];
  const check = (what, got, want) => {
    try { assert.deepEqual(got, want); }
    catch { failed.push(`${name}: ${what}: ${JSON.stringify(got)}, expected ${JSON.stringify(want)}`); }
  };
  const [setup, test] = cases[name];
  let t;
  try {
    t = await start(browser, server, home, setup);
    await test(t, check);
  } catch (e) { failed.push(`${name}: ${e.message}`); }
  finally { await t?.context.close(); }
  console.log(failed.length ? "FAIL" : "ok  ", name);
  return failed;
}

async function runEngine(name) {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-interrupt-focus-"));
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
    await until("styrd starts", () => port(home), Boolean);
    const read = file => fs.readFileSync(path.join(home, file), "utf8").trim();
    const origin = "http://127.0.0.1:" + port(home), token = read("token");
    api = async (url, data) => {
      const r = await fetch(origin + "/api/" + url, { method: data ? "POST" : "GET",
        headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
      assert.equal(r.status, 200, url.replace(/[0-9a-f-]{20,}/g, "id"));
      return r.json();
    };
    browser = await launch(name);
    console.log(name, browser.version());
    const left = Object.keys(cases), failed = [];
    // A few at a time, so that a slow machine does not decide the result.
    await Promise.all(Array.from({ length: 4 }, async () => {
      while (left.length) failed.push(...await run(browser, { origin, token, api }, home, left.shift()));
    }));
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
  require("./probe-result.cjs")("interrupt-focus", name);
}

(async () => {
  for (const name of engines()) await runEngine(name);
})().catch(e => { console.error(e.message); process.exitCode = 1; });
