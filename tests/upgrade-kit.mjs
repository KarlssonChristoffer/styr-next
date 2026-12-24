// Helper for the upgrade tests: builds the earlier versions, runs any of them on scratch data and compares what they hold.
// Everything runs from temporary folders on loopback ports the system picks. Nothing here can reach an installed Styr.
import { execFile, execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import { createRequire } from "node:module";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";

const run = promisify(execFile);
const root = path.resolve(import.meta.dirname, "..");

/** `main` only holds a plan (de507fa), so these stand for "the old Styr": every shape of data and window the user can have. */
export const OLD = {
  "0.2.0": "b98128889376ae1869366b256ba512c71fae5e96",
  "first 0.3.0": "760087375b56498fad6f2d592d7497c11a2f4c66",
  "later 0.3.0": "4aeaab57aa388b91b3d25eb30f0f72c9394f814e",
};
export const NEW = "new";
export { sleep };

const builds = process.env.STYR_UPGRADE_BUILDS || path.join(os.tmpdir(), "styr-upgrade-builds");
const target = process.env.CARGO_TARGET_DIR || path.join(root, "target");
const made = new Map();

/** Where one version's server, pretend agent and window are. Old ones are built once and kept in `STYR_UPGRADE_BUILDS`. */
export function build(version) {
  if (!made.has(version)) made.set(version, version === NEW ? current() : earlier(version));
  return made.get(version);
}

const vite = path.join(root, "app/node_modules/vite/bin/vite.js");

async function current() {
  if (!fs.existsSync(vite)) throw Error("Run npm ci --prefix app first.");
  // A folder of its own, since several of these files can run at once.
  const dist = fs.mkdtempSync(path.join(os.tmpdir(), "styr-upgrade-window-"));
  process.once("exit", () => fs.rmSync(dist, { recursive: true, force: true }));
  await Promise.all([
    run("cargo", ["build", "--locked", "-q", "-p", "styrd", "--bins"], { cwd: root }),
    run(process.execPath, [vite, "build", "--bypass-lock", "--emptyOutDir", "--outDir", dist], { cwd: path.join(root, "app") }),
  ]);
  return place(path.join(target, "debug"), dist);
}

async function earlier(version) {
  const commit = await run("git", ["rev-parse", "--verify", OLD[version] + "^{commit}"], { cwd: root })
    .then(r => r.stdout.trim(), () => { throw Error(`${version} is not here. Run git fetch --unshallow first.`); });
  const kept = path.join(builds, commit);
  if (!fs.existsSync(path.join(kept, "done"))) {
    fs.mkdirSync(builds, { recursive: true });
    const dir = fs.mkdtempSync(kept + "-");
    await run("git", ["archive", "-o", path.join(dir, "source.tar"), commit], { cwd: root });
    await run("tar", ["-xf", "source.tar"], { cwd: dir });
    const env = { ...process.env, CARGO_TARGET_DIR: path.join(dir, "target"), CARGO_PROFILE_DEV_DEBUG: "0" };
    await run("cargo", ["build", "--locked", "-q", "-j2", "-p", "styrd", "--bins"], { cwd: dir, env, maxBuffer: 1 << 26 });
    // The packages differ only in patch versions, so the window is built with those installed here.
    fs.symlinkSync(path.join(root, "app/node_modules"), path.join(dir, "app/node_modules"));
    await run(process.execPath, [vite, "build"], { cwd: path.join(dir, "app") });
    fs.writeFileSync(path.join(dir, "done"), "");
    // Another file may have finished the same build meanwhile.
    try { fs.renameSync(dir, kept); } catch { fs.rmSync(dir, { recursive: true, force: true }); }
  }
  return place(path.join(kept, "target/debug"), path.join(kept, "app/dist"));
}

const place = (bin, dist) => ({ styrd: path.join(bin, "styrd"), fake: path.join(bin, "fake_claude"), dist });

const undo = new WeakMap();
/** Cleans up after a test, the latest first: a server stops and a disk goes before the folder they use. */
export function cleanup(t, step) {
  if (!undo.has(t)) {
    const steps = [];
    undo.set(t, steps);
    t.after(async () => { for (const step of steps.reverse()) await step(); });
  }
  undo.get(t).push(step);
}

/** A scratch folder with a data folder and a project in it, removed after the test. */
export function scratch(t) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "styr-upgrade-"));
  const place = { dir, home: path.join(dir, "home"), project: path.join(dir, "project"), user: path.join(dir, "user") };
  for (const made of [place.home, place.project, place.user]) fs.mkdirSync(made);
  cleanup(t, () => fs.rmSync(dir, { recursive: true, force: true }));
  return place;
}

export async function until(what, get, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const got = await get();
    if (got) return got;
    if (Date.now() > end) throw Error("Timed out: " + what);
    await sleep(15);
  }
}

/** Only true under `unshare -Ur`, where mounts are this process's own. Never mount anything on the machine itself. */
export const ownMounts = () => process.platform === "linux" && !/^\s*0\s+0\s+4294967295/.test(fs.readFileSync("/proc/self/uid_map", "utf8"));

export function mount(t, dir, ...args) {
  if (!ownMounts()) throw Error("Run this under unshare -Urm.");
  execFileSync("mount", args);
  cleanup(t, () => execFileSync("umount", ["-l", dir]));
}

/** A copy of a data folder on a disk of 3 MB. `crowd` fills it but for `left` pages, `room` makes room again. */
export function crowded(t, from, left = 0) {
  const place = scratch(t), ballast = path.join(place.home, "ballast");
  mount(t, place.home, "-t", "tmpfs", "-o", "size=3m", "tmpfs", place.home);
  fs.cpSync(from.home, place.home, { recursive: true });
  const crowd = () => {
    const file = fs.openSync(ballast, "w");
    let pages = 0;
    try { for (;; pages++) fs.writeSync(file, Buffer.alloc(4096)); } catch (e) { if (e.code !== "ENOSPC") throw e; }
    fs.closeSync(file);
    fs.truncateSync(ballast, (pages - left) * 4096);
  };
  return { place, crowd, room: () => fs.rmSync(ballast) };
}

const read = file => { try { return fs.readFileSync(file, "utf8").trim(); } catch { return ""; } };

/**
 * Starts one version's server on a data folder. `refused` holds its own words when it does not start.
 * `wrap` is a command to run it under, for a disk of its own.
 */
export async function start(t, version, { home, user, dir }, { env = {}, wrap = [] } = {}) {
  const { styrd, fake } = await build(version);
  const [program, ...args] = [...wrap, styrd];
  const portFile = path.join(home, "port");
  const before = fs.statSync(portFile, { throwIfNoEntry: false })?.mtimeMs;
  const child = spawn(program, args, { cwd: dir, stdio: ["ignore", "ignore", "pipe"], env: {
    PATH: process.env.PATH, HOME: user, STYR_HOME: home, STYR_PORT: "0", STYR_CLAUDE: fake, FAKE_PACE: "1", ...env } });
  let said = "";
  child.stderr.on("data", d => { said += d; });
  const gone = new Promise(resolve => child.once("close", (code, signal) => resolve(code ?? signal)));
  let code;
  void gone.then(c => { code = c; });
  const port = await until(version + " starts", () => {
    if (code !== undefined) return "none";
    const now = fs.statSync(portFile, { throwIfNoEntry: false })?.mtimeMs;
    return now !== before && read(portFile);
  });
  if (port === "none") return { refused: read(path.join(home, "error.txt")), code, said };
  const token = read(path.join(home, "token"));
  const ask = async (method, url, body) => fetch(`http://127.0.0.1:${port}/api/${url}`, {
    method, headers: { authorization: "Bearer " + token, ...(body ? { "content-type": "application/json" } : {}) },
    body: body && JSON.stringify(body),
  });
  /** The parsed answer, or an error with the server's words. */
  const call = async (method, url, body) => {
    const r = await ask(method, url, body);
    const got = await r.json().catch(() => ({}));
    if (!r.ok) throw Error(`${method} ${url}: ${r.status} ${got.error ?? ""}`);
    return got;
  };
  await until(version + " answers", () => ask("GET", "state").then(r => r.ok, () => false));
  const kill = async () => { child.kill("SIGKILL"); await gone; };
  cleanup(t, kill);
  return {
    version, port: Number(port), token, ask, call, kill, said: () => said,
    quit: async () => { await call("POST", "quit", {}); return gone; },
    thread: async id => (await call("GET", "state")).threads.find(x => x.id === id),
    items: async id => (await call("GET", "threads/" + id)).items,
  };
}

// Two real pictures, so a changed byte or a mixed-up kind shows.
const gif = red => Buffer.concat([Buffer.from("GIF89a\x01\0\x01\0\x80\0\0", "latin1"), Buffer.from([red, 0, 0, 255, 255, 255]),
  Buffer.from(",\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;", "latin1")]);
export const PICTURES = [0, 255].map(red => ({ media: "image/gif", data: gif(red).toString("base64") }));
export const TEXT = "Byt \"namn\" på knappen – Åäö 🐾\n\n\tindragen rad\n<b>inte html</b> \\ ' %";

/** Has a conversation with a server, as the window would. */
export function talk(server, project) {
  const uuid = () => crypto.randomUUID();
  const rest = id => until("the turn ends", async () => {
    const t = await server.thread(id);
    return t.state !== "working" && t;
  });
  const me = {
    rest,
    /** Starts a thread. Gives its ID at once. */
    begin: async (text, images = [], more = {}) => (await server.call("POST", "threads", { cwd: project, uuid: uuid(), text, images, ...more })).id,
    say: (id, text, images = []) => server.call("POST", `threads/${id}/send`, { uuid: uuid(), text, images }),
    patch: (id, patch) => server.call("PATCH", "threads/" + id, patch),
    asked: id => until("a question", async () => (await server.items(id)).find(i => i.kind === "ask" && i.status === "open")),
    async answer(id, body) {
      const { request } = await me.asked(id);
      await server.call("POST", `threads/${id}/answer`, { request, ...body });
      return rest(id);
    },
    async whole(text, images, more) {
      const id = await me.begin(text, images, more);
      await rest(id);
      return id;
    },
    row: (id, text) => server.items(id).then(all => all.find(i => i.kind === "user" && i.text === text)),
  };
  return me;
}

/**
 * Makes one thread of every kind the user can have, through the version's own API and agent. Gives their IDs by name.
 * With `busy` some still work or wait for an answer when it returns.
 */
export async function fill(server, project, { busy = true, turns = 40 } = {}) {
  const me = talk(server, project);
  // 0.2.0 had no question about trust.
  for (const folder of [project, path.dirname(project)]) await server.ask("POST", "trust", { cwd: folder });
  const ids = {};
  const make = {
    async long() {
      const id = ids.long = await me.whole("lång genomgång");
      for (let n = 1; n < turns; n++) {
        await me.say(id, `Fortsätt med del ${n}: ${TEXT}`);
        await me.rest(id);
      }
    },
    async pictures() {
      ids.pictures = await me.whole(TEXT, PICTURES);
      await me.say(ids.pictures, "bild", [PICTURES[1]]);
      await me.rest(ids.pictures);
      await me.patch(ids.pictures, { title: "Mitt eget namn 🐾" });
    },
    async archived() {
      ids.archived = await me.whole("verktyg och sedan klart");
      await me.patch(ids.archived, { archived: true });
    },
    async decided() {
      const id = ids.decided = await me.begin("lov");
      await me.answer(id, { choice: "allow_thread" });
      await me.say(id, "lov igen");
      await me.answer(id, { choice: "deny", message: "Inte i dag – fråga mig först" });
      await me.say(id, "fråga");
      await me.answer(id, { choice: "allow", answers: { "Vilken färg ska knappen ha?": "Något blått, tack" } });
      await me.say(id, "plan");
      await me.answer(id, { choice: "allow" });
    },
    async failed() {
      ids.failed = await me.whole("fel");
    },
    async crashed() {
      ids.crashed = await me.whole("krasch");
    },
    async stopped() {
      const id = ids.stopped = await me.begin("långsamt och avbrutet");
      await until("the slow step", async () => (await server.items(id)).some(i => i.kind === "tool" && i.status === "running"));
      await me.say(id, "Oläst meddelande", [PICTURES[0]]);
      await until("it is queued", async () => (await me.row(id, "Oläst meddelande"))?.status === "queued");
      await server.call("POST", `threads/${id}/stop`, {});
      await me.rest(id);
    },
    ...(busy && {
      async question() { ids.question = await me.begin("fråga"); await me.asked(ids.question); },
      async permission() { ids.permission = await me.begin("lov"); await me.asked(ids.permission); },
      async plan() { ids.plan = await me.begin("plan"); await me.asked(ids.plan); },
      async working() {
        const id = ids.working = await me.begin("långsamt i arbete");
        await until("the slow step", async () => (await server.items(id)).some(i => i.kind === "tool" && i.status === "running"));
        await me.say(id, "Väntar ett", [PICTURES[0]]);
        await me.say(id, "Väntar två", PICTURES);
        await until("both are queued", async () => (await me.row(id, "Väntar två"))?.status === "queued");
      },
    }),
  };
  await Promise.all(Object.values(make).map(one => one()));
  return ids;
}

/** Everything a server shows of its threads, with a fingerprint of every picture's bytes. */
export async function shown(server) {
  const { threads } = await server.call("GET", "state");
  const all = {};
  await Promise.all(threads.map(async thread => {
    const items = await server.items(thread.id);
    for (const item of items) {
      if (item.images) item.images = await Promise.all(item.images.map(async id => {
        const r = await server.ask("GET", "images/" + id);
        if (!r.ok) return `${id} is missing`;
        return `${id} ${r.headers.get("content-type")} ${createHash("sha256").update(Buffer.from(await r.arrayBuffer())).digest("hex")}`;
      }));
    }
    all[thread.id] = { thread, items };
  }));
  return all;
}

/** Reads the file itself, whichever version wrote it. Only for a closed server. */
export function rows(home, query, ...given) {
  const db = new DatabaseSync(path.join(home, "styr.db"), { readOnly: true });
  try {
    return db.prepare(query).all(...given);
  } finally {
    db.close();
  }
}

const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
/** Earlier versions saved what the agent wrote about its error, which can hold keys. The first start takes that away, and nothing else. */
const forgotten = (error, now) => typeof error === "string" && /^Claude Code (stängdes oväntat|exited unexpectedly): fake crash$/.test(error) &&
  now === error.replace("fake crash", "Styr no longer keeps what it wrote about the error, since that can hold private details.");
/** Not the user's data: when it last moved, what it does this moment, and how it asks for attention. */
const PASSING = new Set(["activity", "unread", "wants", "updated"]);

/**
 * What differs between two readings of the same data, except what a restart is meant to change. An empty list is the promise.
 * `cut` names threads that worked or waited for an answer. Those may say so, once, last in the thread. With `older` the
 * reading is by an earlier version, which leaves out what it has no name for.
 */
export function changes(before, after, cut = [], older = false) {
  const found = [];
  for (const [id, { thread, items }] of Object.entries(before)) {
    const now = after[id], name = `${thread.title.slice(0, 24)}: `;
    if (!now) { found.push(name + "the thread is gone"); continue; }
    const wasCut = cut.includes(id);
    for (const key of Object.keys(thread)) {
      if (PASSING.has(key) || same(thread[key], now.thread[key]) || (key === "error" && forgotten(thread[key], now.thread[key]))) continue;
      if (older && now.thread[key] === undefined) continue;
      if (wasCut && (["state", "error", "unsent"].includes(key))) continue;
      found.push(`${name}${key} was ${JSON.stringify(thread[key])}, is ${JSON.stringify(now.thread[key])}`);
    }
    for (const item of items) {
      const later = now.items.find(i => i.id === item.id);
      const what = name + item.kind + " " + JSON.stringify(item.text ?? item.request ?? item.name ?? "").slice(0, 40) + " ";
      if (!later) { found.push(what + "is gone"); continue; }
      for (const key of Object.keys(item)) {
        if (same(item[key], later[key]) || (wasCut && settled(item, later, key))) continue;
        if (item.kind === "turn" && key === "error" && forgotten(item[key], later[key])) continue;
        // No earlier version has a word for uncertain. It offers the message again as one that failed.
        if (older && item.kind === "user" && key === "status" && item.status === "uncertain" && later.status === "failed") continue;
        found.push(`${what}${key} was ${JSON.stringify(item[key])}, is ${JSON.stringify(later[key])}`);
      }
    }
    const order = now.items.map(i => i.id).filter(i => items.some(x => x.id === i));
    if (!same(order, items.map(i => i.id).filter(i => order.includes(i)))) found.push(name + "the order changed");
    const more = now.items.filter(i => !items.some(x => x.id === i.id));
    if (more.length > (wasCut ? 1 : 0) || more.some(i => i.kind !== "note")) found.push(`${name}${more.length} new items: ${JSON.stringify(more).slice(0, 200)}`);
  }
  for (const [id, { thread }] of Object.entries(after)) if (!before[id]) found.push(`${thread.title}: a thread nobody made`);
  return found;
}

/** What a restart may do to work that was cut off. A message goes from waiting to one the user is asked to look at. */
function settled(item, later, key) {
  if (key === "status") {
    if (item.kind === "user") return ["sending", "queued"].includes(item.status) && ["failed", "uncertain"].includes(later.status);
    if (item.kind === "ask") return item.status === "open" && later.status === "gone";
    if (item.kind === "tool") return item.status === "running" && later.status === "stopped";
  }
  if (item.kind === "tool" && item.status === "running") return key === "ended" || key === "inside";
  return item.kind === "text" && !item.done && (key === "done" || (key === "text" && later.text.startsWith(item.text.slice(0, 200))));
}

/** The threads `fill` leaves at work or waiting for an answer. */
export const cutOff = ids => ["question", "permission", "plan", "working"].map(name => ids[name]);

const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
let browser;

/**
 * One user's browser storage, which every version's window shares because they share an address. It is the installed window's
 * own address, so nothing listens for it. A closed window loses its tab, not this.
 */
export async function profile(t) {
  const need = createRequire(import.meta.url);
  browser ??= (async () => {
    const { chromium } = (() => { try { return need("playwright"); } catch { return need("playwright-core"); } })();
    return chromium.launch({ args: ["--disable-features=LocalNetworkAccessChecks"] });
  })();
  const context = await (await browser).newContext({ viewport: { width: 1300, height: 850 } });
  cleanup(t, () => context.close());
  let dist;
  await context.route("http://tauri.localhost/**", route => {
    const { pathname } = new URL(route.request().url());
    const file = path.join(dist, pathname === "/" ? "index.html" : pathname);
    if (!fs.existsSync(file)) return route.fulfill({ status: 404 });
    return route.fulfill({ contentType: TYPES[path.extname(file)] ?? "application/octet-stream", body: fs.readFileSync(file) });
  });
  return {
    async open(version, server, folder) {
      ({ dist } = await build(version));
      const page = await context.newPage();
      page.setDefaultTimeout(8000);
      await page.addInitScript(f => { localStorage.folder ??= f; }, folder);
      await page.goto(`http://tauri.localhost/#port=${server.port}&token=${server.token}`);
      await page.locator("nav .thread").first().waitFor();
      const box = page.locator("main .composer textarea");
      const go = async title => {
        await page.locator("nav .thread", { hasText: title }).first().click();
        await page.locator("main header", { hasText: title }).waitFor();
        await sleep(300);
      };
      return {
        page, box, go,
        fresh: async () => { await page.locator(".new").first().click(); await sleep(300); },
        attach: (buffer, mimeType) => page.locator("main .composer input[type=file]").setInputFiles({ name: "picture", mimeType, buffer }),
        attached: () => page.locator("main .composer img").count(),
        shown: () => page.locator("body").innerText(),
        /** What a user finds under a title: the message box, and what the thread shows. */
        async find(title) {
          await go(title);
          return { box: await box.inputValue(), pictures: await page.locator("main .composer img").count(), thread: await page.locator("main").innerText() };
        },
        stored: () => page.evaluate(() => JSON.stringify(localStorage)),
        close: () => page.close(),
      };
    },
  };
}
/** Call once after all tests in a file that uses `profile`. */
export const closeBrowser = async () => (await browser)?.close();
export const SMALL = gif(9);
/** Too large to keep twice in the browser's text storage. */
export const LARGE = Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), Buffer.from(Array.from({ length: 1.2e6 }, (_, i) => (i * 7919) >> 5 & 255))]);
