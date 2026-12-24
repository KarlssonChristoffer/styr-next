// Measures scrolling through a 10,000-message thread while fake agents stream, with and without search.
// Uses the real styrd and the built window on loopback, with scratch data that is removed afterwards.
// It reports timings but sets no limit on them. It fails when scrolling, streaming, search or cleanup did not happen.
//
//   npm ci --prefix app && npm run build --prefix app
//   cargo build --release --locked -p styrd --bins
//   node tests/scroll-performance.test.cjs --recent  # normal 120 rows
//   node tests/scroll-performance.test.cjs           # all 10,000 rows
//   node --test tests/scroll-frames.test.cjs        # negative controls
//
// Needs Node 22.13 or newer (node:sqlite) and a Playwright that Node can already resolve. Settings, all optional:
//   STYR_SCROLL_BIN       folder with styrd and fake_claude (default target/release)
//   STYR_SCROLL_CHANNEL   chrome or msedge (default: Playwright's own Chromium)
//   STYR_SCROLL_HEADED=1  show the window; keep it in front and leave the mouse alone
//   STYR_SCROLL_TRIALS    trials per scenario, at least 10
//   STYR_SCROLL_MINUTES   the whole run stops after this long (default 5)
const assert = require("node:assert/strict");
const { execFile, spawn } = require("node:child_process");
const { randomUUID, randomBytes } = require("node:crypto");
const fs = require("node:fs");
const http = require("node:http");
const os = require("node:os");
const path = require("node:path");
const { setTimeout: sleep } = require("node:timers/promises");

const ROOT = path.resolve(__dirname, "..");
const DIST = path.join(ROOT, "app", "dist");
const BIN = path.resolve(process.env.STYR_SCROLL_BIN || path.join(ROOT, "target", "release"));
const EXE = process.platform === "win32" ? ".exe" : "";
const recent = process.argv.includes("--recent");
const TRIALS = Number(process.env.STYR_SCROLL_TRIALS || 10);
const MINUTES = Number(process.env.STYR_SCROLL_MINUTES || 5);
const MESSAGES = 10_000;
const THREADS = 20;
/** The measured thread and three others. */
const STREAMING = 4;
const SHORT = 40;
/** Milliseconds between pieces of six characters: about 250 characters a second from each agent. */
const PACE = 24;
/** Wheel events in a trial, and the clock they follow. */
const TICKS = 120;
const TICK_MS = 1000 / 60;
const VIEWPORT = { width: 1360, height: 850 };
const MB = 1024 * 1024;
const MIN_FREE = 768 * MB;
const MAX_TAKEN = 4096 * MB;
const FIRST = "amberfirstmessage";
/** Each is in every second thread, so a search visibly changes the list. */
const WORDS = ["lantern", "harbour", "orchard", "compass"];

const began = Date.now();
/** Progress goes to stderr, the result to stdout. */
const say = (what) => console.error(`${((Date.now() - began) / 1000).toFixed(1)} s  ${what}`);
const run = "styrscroll-" + randomBytes(6).toString("hex");
const undo = [];
let closing = false;
/** Says how to undo a step. Nothing new starts once the cleaning has begun. */
function later(name, act) {
  if (closing) throw new Error("Already closing");
  undo.push([name, act]);
}
const id = (n) => `scroll-${String(n).padStart(2, "0")}`;
const round = (n) => Math.round(n * 10) / 10;
const sorted = (all) => [...all].sort((a, b) => a - b);
const median = (all) => {
  const s = sorted(all), half = s.length >> 1;
  return s.length % 2 ? s[half] : (s[half - 1] + s[half]) / 2;
};

async function until(what, check, ms = 15_000) {
  const end = Date.now() + ms;
  for (;;) {
    const got = await check();
    if (got) return got;
    if (Date.now() > end) throw new Error(`Timed out: ${what}`);
    await sleep(25);
  }
}

// ---- Scratch data ----

function makeScratch() {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), run + "-")));
  fs.writeFileSync(path.join(dir, "owner"), run);
  later("scratch data", async () => {
    // Only a real folder that this run made and marked is ever removed.
    assert(path.isAbsolute(dir) && path.basename(dir).startsWith(run + "-") && fs.lstatSync(dir).isDirectory());
    assert.equal(fs.readFileSync(path.join(dir, "owner"), "utf8"), run);
    fs.rmSync(dir, { recursive: true, maxRetries: 20, retryDelay: 100 });
    assert(!fs.existsSync(dir));
  });
  for (const name of ["home", "data", "project", "bin"]) fs.mkdirSync(path.join(dir, name));
  // Names of their own, so that what is left after a run can be told from any other Styr.
  for (const name of ["styrd", "fake_claude"]) fs.copyFileSync(path.join(BIN, name + EXE), path.join(dir, "bin", `${name}-${run}${EXE}`));
  return dir;
}

function message(n, at, words) {
  const word = words[n % words.length];
  if (n % 2 === 0) return { kind: "user", uuid: randomUUID(), text: at === 0 ? `Start here: ${FIRST}` : `Message ${n}: please check the ${word}.`, images: [], status: "read" };
  let text = `Reply ${n}: the **${word}** is checked, see \`src/part-${n % 97}.ts\`.`;
  if (n % 20 === 9) text += "\n\n- one thing changed\n- the tests pass";
  if (n % 50 === 25) text += `\n\n\`\`\`ts\nconst part${n} = items.map((i) => i.id);\n\`\`\``;
  return { kind: "text", text, done: true };
}

function seed(dir) {
  const { DatabaseSync } = require("node:sqlite");
  const db = new DatabaseSync(path.join(dir, "data", "styr.db"));
  try {
    const addThread = db.prepare("INSERT INTO threads (id, data) VALUES (?, ?)");
    const addItem = db.prepare("INSERT INTO items (thread, data) VALUES (?, ?)");
    const start = Date.now() - 86_400_000;
    db.exec("BEGIN");
    for (let t = 0; t < THREADS; t++) {
      const thread = { id: id(t), title: `Scroll test ${t}`, cwd: path.join(dir, "project"), copy: false, model: null, mode: null, model_now: null,
        mode_now: null, session: null, state: "idle", activity: null, created: start + t, updated: start + t, archived: false, unread: false, branch: null, pr: null };
      addThread.run(thread.id, JSON.stringify(thread));
      const words = t % 2 ? WORDS.slice(2) : WORDS.slice(0, 2);
      const many = t ? SHORT : MESSAGES;
      for (let n = 0; n < many; n++) addItem.run(thread.id, JSON.stringify({ id: 0, ts: start + n, ...message(n, t ? 1 : n, [...words, ...words].slice(n % 4 >> 1)) }));
    }
    db.exec("COMMIT");
    assert.equal(db.prepare("SELECT COUNT(*) AS n FROM items WHERE thread = ?").get(id(0)).n, MESSAGES);
  } finally {
    db.close();
  }
}

// ---- The programs ----

async function startServer(dir, origin) {
  if (closing) throw new Error("Already closing");
  const data = path.join(dir, "data"), home = path.join(dir, "home"), portFile = path.join(data, "port");
  fs.rmSync(portFile, { force: true });
  // Nothing else from this environment goes in: no keys, no profile, no Git project above the scratch folder.
  const env = { HOME: home, USERPROFILE: home, APPDATA: home, LOCALAPPDATA: home, TEMP: home, TMP: home, TMPDIR: home, GIT_CEILING_DIRECTORIES: dir,
    STYR_HOME: data, STYR_PORT: "0", STYR_DEV_ORIGIN: origin, STYR_CLAUDE: path.join(dir, "bin", `fake_claude-${run}${EXE}`), FAKE_PACE: String(PACE) };
  for (const name of ["PATH", "SystemRoot", "windir", "ComSpec"]) if (process.env[name]) env[name] = process.env[name];
  const child = spawn(path.join(dir, "bin", `styrd-${run}${EXE}`), [], { cwd: dir, env, stdio: "ignore", windowsHide: true });
  let failed;
  const gone = new Promise((ok) => { child.once("exit", ok); child.once("error", (e) => { failed = e; ok(); }); });
  const server = { api: null, port: 0, token: "" };
  let stopping;
  server.stop = () => (stopping ??= (async () => {
    // Our own instance, never an installed one: the port and key come from the scratch folder.
    await server.api?.("POST", "/api/quit", {}).catch(() => {});
    if (await Promise.race([gone.then(() => true), sleep(10_000)])) return;
    child.kill("SIGKILL");
    await Promise.race([gone, sleep(5000)]);
    throw new Error("styrd did not close by itself");
  })());
  later("styrd", server.stop);
  await until("styrd started", () => {
    if (failed || child.exitCode !== null) throw new Error("styrd did not start");
    return fs.existsSync(portFile) && Number(fs.readFileSync(portFile, "utf8")) > 0;
  });
  server.port = Number(fs.readFileSync(portFile, "utf8"));
  server.token = fs.readFileSync(path.join(data, "token"), "utf8").trim();
  server.api = async (method, where, body) => {
    const r = await fetch(`http://127.0.0.1:${server.port}${where}`, { method, signal: AbortSignal.timeout(10_000),
      headers: { authorization: `Bearer ${server.token}`, "content-type": "application/json" }, body: body && JSON.stringify(body) });
    if (!r.ok) throw new Error(`${method} ${where} returned ${r.status}`);
    return r.json();
  };
  return server;
}

async function serveWindow() {
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2" };
  const files = new Map(fs.readdirSync(DIST, { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).map((f) => {
    const file = path.join(f.parentPath, f.name);
    return ["/" + path.relative(DIST, file).split(path.sep).join("/"), file];
  }));
  const server = http.createServer((req, res) => {
    const where = new URL(req.url, "http://127.0.0.1").pathname;
    const file = files.get(where === "/" ? "/index.html" : where);
    if (!file) return res.writeHead(404).end();
    res.writeHead(200, { "content-type": types[path.extname(file)] || "application/octet-stream" });
    fs.createReadStream(file).pipe(res);
  });
  await new Promise((ok, no) => server.once("error", no).listen(0, "127.0.0.1", ok));
  later("page server", () => new Promise((ok) => { server.close(ok); server.closeAllConnections(); }));
  return `http://127.0.0.1:${server.address().port}`;
}

/** Processes with this run's own name in their command line, other than this one. */
function left() {
  const windows = process.platform === "win32";
  const ask = `Get-CimInstance Win32_Process | Where-Object { $_.ProcessId -ne $PID -and $_.CommandLine -like '*${run}*' } | ForEach-Object { $_.ProcessId }`;
  const [program, args] = windows ? ["powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", ask]] : ["ps", ["-axww", "-o", "pid=,command="]];
  return new Promise((ok, no) => execFile(program, args, { timeout: 20_000, maxBuffer: 8 * MB, windowsHide: true }, (e, out) => {
    if (e) return no(new Error("Could not list processes"));
    ok(out.split("\n").filter((l) => l.trim() && (windows || l.includes(run))).map((l) => parseInt(l, 10)).filter((pid) => pid && pid !== process.pid));
  }));
}

async function noneLeft() {
  let pids = [];
  for (let i = 0; i < 20; i++) {
    pids = await left();
    if (!pids.length) return;
    await sleep(250);
  }
  for (const pid of pids) try { process.kill(pid, "SIGKILL"); } catch { /* Already gone. */ }
  throw new Error(`${pids.length} processes had to be killed`);
}

/** Every step runs, whatever happens to the others. The scratch folder goes last. */
async function cleanUp() {
  closing = true;
  const wrong = [];
  const step = async (name, act) => {
    try {
      await Promise.race([act(), sleep(30_000, undefined, { ref: false }).then(() => { throw new Error("took too long"); })]);
    } catch (e) {
      wrong.push(`${name}: ${String(e.message).split("\n")[0]}`);
    }
  };
  const [scratch, ...rest] = undo.splice(0);
  for (const [name, act] of rest.reverse()) await step(name, act);
  await step("processes", noneLeft);
  if (scratch) await step(...scratch);
  return wrong;
}

// ---- In the page ----

// Start on a real frame so a pause before the first wheel response is included too.
function record() {
  const view = document.querySelector("main .view");
  const frames = window.scrollFrames = [];
  return new Promise(resolve => {
    function beat(at) {
      if (window.scrollFrames !== frames) return;
      frames.push([at, view ? view.scrollTop : 0]);
      if (frames.length === 1) resolve();
      requestAnimationFrame(beat);
    }
    requestAnimationFrame(beat);
  });
}

function intervalOf(idle) {
  const gaps = idle.slice(1).map(([at], i) => at - idle[i][0]).filter(ms => ms > 1 && ms < 50);
  assert(gaps.length >= 30, "Too few valid frame intervals to calibrate: " + gaps.length);
  return median(gaps);
}

// Deadlines run outside the page, even if its main thread stops responding.
async function bounded(work, ms, reason) {
  let timer;
  const timeout = new Promise((_, no) => { timer = setTimeout(() => no(new Error(reason)), ms); });
  try { return await Promise.race([work, timeout]); }
  finally { clearTimeout(timer); }
}

async function finish(page, minimum, timeout = 10_000) {
  return bounded(page.evaluate(async minimum => {
    const frames = window.scrollFrames;
    const start = frames.length;
    for (;;) {
      await new Promise(requestAnimationFrame);
      if (frames !== window.scrollFrames) throw new Error("Recording replaced");
      const last = frames.at(-1);
      if (minimum === null ? frames.length >= 61 :
        frames.length >= start + 3 && last[1] >= minimum &&
        frames.at(-2)[1] === last[1] && frames.at(-3)[1] === last[1]) {
        window.scrollFrames = null;
        return frames;
      }
    }
  }, minimum), timeout, minimum === null ? "Could not calibrate within the deadline" : "Scroll did not settle within " + timeout + " ms");
}

/** What a person would see: the message in the middle of the view, and how much the answer being written holds. */
function look(previous) {
  const view = document.querySelector("main .view");
  const box = view.getBoundingClientRect();
  let row;
  for (let y = 0; y < 100 && !row; y += 10) row = document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2 + y)?.closest("[data-key]");
  if (!row) throw new Error("No visible message at the centre of the view");
  const key = row.dataset.key;
  const offset = box.top - row.getBoundingClientRect().top;
  // Item IDs are shared across threads. Count actual rows, not skipped IDs.
  const rows = [...view.querySelectorAll("[data-key]")];
  const passed = rows.indexOf(row) - Math.max(0, rows.findIndex(r => r.dataset.key === previous));
  const last = [...view.querySelectorAll(".row.answer")].at(-1);
  return { key, offset, passed, top: view.scrollTop, height: view.scrollHeight, shown: view.clientHeight, answer: `${last.dataset.key}:${last.textContent.length}` };
}

function summary(trials, interval) {
  const gaps = trials.flatMap((t) => t.gaps);
  const dropped = trials.map((t) => t.dropped);
  const all = dropped.reduce((a, b) => a + b, 0);
  return {
    trials: trials.length, frames: gaps.length, gap_median_ms: round(median(gaps)), gap_p95_ms: round(sorted(gaps)[Math.floor(gaps.length * 0.95)]), gap_worst_ms: round(Math.max(...gaps)),
    trial_worst_ms: trials.map((t) => Math.round(Math.max(...t.gaps))), whole_items_per_trial: trials.map((t) => t.whole),
    trial_worst_median_ms: round(median(trials.map((t) => Math.max(...t.gaps)))), dropped: all, dropped_percent: round((100 * all) / (all + gaps.length)),
    dropped_per_trial: dropped, gaps_over_50_ms: gaps.filter((g) => g > 50).length, interval_ms: round(interval),
  };
}

// ---- The run ----

async function measure(stop) {
  assert(Number.isInteger(TRIALS) && TRIALS >= 10, "STYR_SCROLL_TRIALS must be at least 10");
  for (const file of [path.join(DIST, "index.html"), path.join(BIN, "styrd" + EXE), path.join(BIN, "fake_claude" + EXE)]) assert(fs.existsSync(file), `Build first. Missing: ${path.relative(ROOT, file)}`);
  let chromium;
  try { ({ chromium } = require("playwright-core")); } catch { ({ chromium } = require("playwright")); }

  const dir = makeScratch();
  const origin = await serveWindow();
  // The server makes its own database first. The history goes in while it is closed.
  await (await startServer(dir, origin)).stop();
  seed(dir);
  const server = await startServer(dir, origin);
  await server.api("POST", "/api/trust", { cwd: path.join(dir, "project") });

  const channel = process.env.STYR_SCROLL_CHANNEL;
  const headless = process.env.STYR_SCROLL_HEADED !== "1";
  // Playwright would otherwise end this program at Ctrl+C, before the cleaning.
  const browser = await chromium.launch({ headless, handleSIGINT: false, handleSIGTERM: false, handleSIGHUP: false, ...(channel ? { channel } : {}),
    args: [`--styr-run=${run}`, "--js-flags=--max-old-space-size=1024", "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1"] });
  later("browser", () => browser.close());
  browser.on("disconnected", () => stop(new Error("The browser closed")));
  const page = await browser.newPage({ viewport: VIEWPORT });
  page.setDefaultTimeout(30_000);
  page.on("crash", () => stop(new Error("The page crashed")));
  const wrong = [];
  page.on("pageerror", (e) => wrong.push(e.name));
  page.on("request", (r) => { if (new URL(r.url()).hostname !== "127.0.0.1") wrong.push("a request left this computer"); });
  let sockets = 0;
  const pieces = new Map();
  /** Whole items in the open thread: a message, or an answer that starts or ends. The window goes through all rows for each. */
  let items = 0;
  page.on("websocket", (ws) => {
    sockets++;
    ws.on("framereceived", ({ payload }) => {
      const news = JSON.parse(String(payload));
      if (news.t === "item" && news.thread === id(0)) items++;
      if (news.t === "more") pieces.set(news.thread, (pieces.get(news.thread) ?? 0) + 1);
    });
  });
  const searches = [];
  page.on("response", (r) => { const url = new URL(r.url()); if (url.pathname === "/api/search") searches.push([url.searchParams.get("q"), r.status()]); });

  await page.goto(`${origin}/#port=${server.port}&token=${server.token}`);
  const list = page.locator("nav button.thread");
  await until("the thread list", async () => (await list.count()) === THREADS);

  // Calibrate on the loaded list, not an empty tab that may not be painting yet.
  await bounded(page.evaluate(record), 10_000, "No initial frame to calibrate");
  const interval = intervalOf(await finish(page, null));

  const field = page.getByLabel("Search threads");
  if (!recent) {
    await field.fill(FIRST);
    await until("the first message found", async () => (await list.count()) === 1);
  }
  const opening = Date.now();
  await list.filter({ hasText: "Scroll test 0" }).click();
  const rows = recent ? 120 : MESSAGES;
  // A search draws only the rows around the match. The rest come a few hundred at a time, as when the user asks for them.
  if (!recent) await page.evaluate(async () => {
    const frame = () => new Promise(requestAnimationFrame);
    while (!document.querySelector("main .view [data-key]")) await frame();
    for (let more; (more = document.querySelector("main .view :is(.older, .later) button")); await frame()) more.click();
  });
  await page.waitForFunction((n) => document.querySelectorAll("main .view [data-key]").length === n, rows);
  const opened = Date.now() - opening;
  await field.fill("");
  await until("the whole list again", async () => (await list.count()) === THREADS);
  say(`${rows} rows drawn in ${opened} ms`);

  // Keeps the agents writing: whoever is done gets another message.
  const streaming = Array.from({ length: STREAMING }, (_, t) => id(t));
  let going = true;
  const keeper = (async () => {
    while (going) {
      const { threads } = await server.api("GET", "/api/state");
      await Promise.all(threads.filter((t) => streaming.includes(t.id) && t.state !== "working").map((t) => server.api("POST", `/api/threads/${t.id}/send`, { uuid: randomUUID(), text: "lång" })));
      await sleep(250);
    }
  })();
  keeper.catch(stop);
  later("streaming", async () => { going = false; await keeper; });
  await until("every agent writing", () => streaming.every((t) => pieces.get(t) > 20));

  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Performance.enable");
  const heap = async () => (await cdp.send("Performance.getMetrics")).metrics.find((m) => m.name === "JSHeapUsedSize").value;
  const pixels = async () => (await cdp.send("Page.captureScreenshot", { format: "png", clip: { ...box, scale: 1 } })).data;
  const view = page.locator("main .view");
  const box = await view.boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);

  async function trial(part, search) {
    // The parts follow each other, so ten trials pass every message. Both scenarios get the same parts.
    const { height, shown } = await page.evaluate(look);
    const from = Math.floor(((height - shown) * part) / TRIALS), to = Math.ceil(((height - shown) * (part + 1)) / TRIALS);
    await view.evaluate((el, top) => { el.scrollTop = top; }, from);
    const word = WORDS[part % WORDS.length];
    if (search) await field.focus();
    await sleep(150);
    const before = await page.evaluate(look);
    // A picture of so long a page can take seconds, so only the first trial of each scenario is compared by its pixels.
    const picture = part === 0 && await pixels();
    const had = new Map(pieces), asked = searches.length, hadItems = items;
    await bounded(page.evaluate(record), 10_000, "No initial frame to record");
    const began = performance.now();
    // Like a real wheel, it does not wait for the page to keep up. What the page has not taken in yet queues in the browser.
    const wheel = (async () => {
      const sent = [];
      for (let i = 0; i < TICKS; i++) {
        sent.push(page.mouse.wheel(0, (to - from) / TICKS));
        await sleep(Math.max(0, began + (i + 1) * TICK_MS - performance.now()));
      }
      await Promise.all(sent);
    })();
    const typing = (async () => {
      // Slower than the 120 ms the list waits, so a page that keeps up searches for nearly every letter.
      for (const letter of search ? word : "") {
        await page.keyboard.type(letter);
        await sleep(200);
      }
      // A page that is behind searches late. The recording goes on until the whole word has its answer.
      if (search) await until("the search result", () => searches.some(([q], i) => i >= asked && q === word));
    })();
    await bounded(Promise.all([wheel, typing]), 20_000, "Input or search did not complete in 20 s");
    const frames = await finish(page, before.top + (to - from) * 0.9);
    const ms = performance.now() - began;
    const whole = items - hadItems;
    const wrote = streaming.map((t) => (pieces.get(t) ?? 0) - (had.get(t) ?? 0));
    const after = await page.evaluate(look, before.key);
    const changed = part > 0 || picture !== await pixels();
    const name = `${search ? "search" : "plain"} trial ${part + 1}`;
    assert(frames.length > 3, `${name}: too few frames`);
    const gaps = frames.slice(1).map(([at], i) => at - frames[i][0]);
    const moved = frames.slice(1).filter(([, top], i) => top !== frames[i][1]).length;
    // A long agent answer can fill more than a whole trial in the normal 120-row view.
    const withinAnswer = after.key === before.key && after.offset > before.offset + shown / 2;
    assert(moved >= 2 && changed && (after.passed > 0 || withinAnswer), `${name}: the view did not visibly scroll`);
    assert(after.top - before.top > (to - from) * 0.9, `${name}: scrolled ${Math.round(after.top - before.top)} of ${to - from} px`);
    assert(wrote.every((n) => n > 0) && after.answer !== before.answer, `${name}: an agent was not writing`);
    say(`${name}: ${frames.length} frames, worst gap ${Math.round(Math.max(...gaps))} ms, ${Math.round(ms)} ms, ${whole} whole items`);
    let found = 0;
    if (search) {
      const did = searches.slice(asked);
      assert(did.length > 0 && did.every(([, status]) => status === 200), `${name}: search did not run while scrolling`);
      await until("the filtered list", async () => (found = await list.count()) === THREADS / 2, 5000);
      found = did.length;
      await field.fill("");
      await until("the whole list again", async () => (await list.count()) === THREADS);
    }
    return { gaps, dropped: gaps.reduce((sum, g) => sum + Math.max(0, Math.round(g / interval) - 1), 0), moved, ms, wrote, whole, searches: found,
      px: after.top - before.top, messages: after.passed, tops: frames.map(([, top]) => top), height, shown, heap: await heap() };
  }

  const plain = [], searching = [];
  for (let part = 0; part < TRIALS; part++) {
    // Every other pair is turned around, so that a slow drift hits both alike.
    for (const search of part % 2 ? [true, false] : [false, true]) (search ? searching : plain).push(await trial(part, search));
  }
  going = false;
  await keeper;
  assert.deepEqual(wrong, [], "Errors in the page");
  assert.equal(sockets, 1, "The window lost its connection during the run");

  /** The share of the thread that was inside the view in some recorded frame. */
  const seen = (trials) => {
    const parts = trials.flatMap((t) => t.tops.map((top) => [top, top + t.shown])).sort((a, b) => a[0] - b[0]);
    let end = 0, sum = 0;
    for (const [a, b] of parts) { sum += Math.max(0, b - Math.max(a, end)); end = Math.max(end, b); }
    return round((100 * sum) / Math.max(...trials.map((t) => t.height)));
  };
  const proof = (trials) => {
    const least = (what) => Math.round(Math.min(...trials.map(what)));
    return { px_least: least((t) => t.px), messages_passed_least: least((t) => t.messages), frames_moved_least: least((t) => t.moved), thread_in_view_percent: seen(trials), trial_ms_median: Math.round(median(trials.map((t) => t.ms))),
      pieces_per_agent_least: least((t) => Math.min(...t.wrote)), pieces_all: trials.reduce((n, t) => n + t.wrote.reduce((a, b) => a + b, 0), 0), searches: trials.reduce((n, t) => n + t.searches, 0) };
  };
  return {
    system: { os: `${os.type()} ${os.release()} ${os.arch()}`, cpus: os.cpus().length, memory_gb: round(os.totalmem() / 1024 / MB), node: process.version, browser: `${channel || "chromium"} ${browser.version()}`, headless },
    setup: { messages: MESSAGES, threads: THREADS, streaming: STREAMING, initial_rows: rows, opened_ms: opened, page_heap_peak_mb: Math.round(Math.max(...[...plain, ...searching].map((t) => t.heap)) / MB) },
    plain: { ...summary(plain, interval), ...proof(plain) },
    search: { ...summary(searching, interval), ...proof(searching) },
    // The scenarios meet different numbers of whole items by chance. Compare them where none arrived.
    without_whole_items: Object.fromEntries([["plain", plain], ["search", searching]].map(([name, trials]) => {
      const calm = trials.filter((t) => !t.whole);
      return [name, calm.length ? summary(calm, interval) : null];
    })),
  };
}

module.exports = { intervalOf, record, finish, summary };
if (require.main === module) (async () => {
  const free = os.freemem();
  let lowest = free;
  let stop;
  const stopped = new Promise((_, no) => { stop = no; });
  stopped.catch(() => {});
  const timer = setTimeout(() => stop(new Error(`Stopped after ${MINUTES} minutes`)), MINUTES * 60_000);
  // Counts the whole computer, so other programs can stop the run too. That is the safe side.
  const guard = setInterval(() => {
    const now = os.freemem();
    lowest = Math.min(lowest, now);
    if (now < MIN_FREE || free - now > MAX_TAKEN) stop(new Error("Stopped to protect the computer's memory"));
  }, 500);
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => stop(new Error(`Stopped by ${signal}`)));
  let result, failure;
  try {
    result = await Promise.race([measure((e) => stop(e)), stopped]);
  } catch (e) {
    failure = String(e.message).split("\n")[0];
  }
  clearTimeout(timer);
  clearInterval(guard);
  const wrong = await cleanUp();
  if (result) console.log(JSON.stringify({ ...result, run: { seconds: Math.round((Date.now() - began) / 1000), system_memory_taken_mb: Math.round((free - lowest) / MB) } }, null, 1).replace(/\[\s+([\d,\s]+?)\s+\]/g, (_, all) => `[${all.replace(/\s+/g, " ")}]`));
  if (failure) console.error("FAILED", failure);
  console.log(wrong.length ? `CLEANUP FAILED ${wrong.join("; ")}` : "Cleanup verified: no process of this run and no scratch folder left");
  // Whatever an interrupted step still waits for must not keep this open.
  process.exit(failure || wrong.length ? 1 : 0);
})();
