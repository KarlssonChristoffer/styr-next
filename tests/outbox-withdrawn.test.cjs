// A follow-up is saved, but its sender loses the answer and the connection. Another client takes it back.
// The sender must then have a way out of Try again, without losing newer text or other messages.
//
// Two separate browser profiles, a private loopback styrd, fake_claude and a scratch folder. Never an existing server.
// Run from a checkout with app/dist built and `cargo build --locked -p styrd --bins` done, with its CARGO_TARGET_DIR.
// Exit code 0: resolved. 1: the sender is stuck or lost something. 2: the probe itself did not get that far.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const dist = path.resolve("app/dist");
const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const images = [{ media: "image/gif", data: "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==" }];
const TAKEN = "Follow-up that is taken back", OTHER = "Another unsent follow-up", NEWER = "Newer edit", REUSED = "Text the server never got";
const wrong = [];
const check = (ok, what) => { console.log(ok ? "ok    " : "FAILED", what); if (!ok) wrong.push(what); };

function loadPlaywright() {
  try { return require("playwright-core"); } catch { return require("playwright"); }
}

async function until(what, test) {
  for (const end = Date.now() + 10_000; Date.now() < end; await sleep(50)) if (await test()) return;
  throw new Error("Timed out: " + what);
}

/** One client with its own storage. `drop` loses the next send on its way. `cut` lets it reach the server, then goes offline.
 * `blind` keeps the socket but loses every send and receipt. */
async function client(browser, server, thread, seed) {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.setDefaultTimeout(10_000);
  const state = { offline: false, drop: false, cut: false, blind: false, lost: 0, told: 0 };
  const lines = new Set();
  await context.routeWebSocket("**/ws", ws => {
    if (state.offline) return void ws.close();
    const real = ws.connectToServer();
    lines.add(ws);
    ws.onMessage(m => real.send(m));
    real.onMessage(m => { if (!state.offline) ws.send(m); });
  });
  await context.route("**/*", async route => {
    const url = new URL(route.request().url());
    if (url.protocol === "blob:" || url.origin === server.window) return route.continue();
    if (url.origin !== server.origin || state.offline) return route.abort();
    if (state.blind && /\/(send|withdraw)$/.test(url.pathname)) return route.abort();
    if (!url.pathname.endsWith("/send") || route.request().method() !== "POST" || !(state.drop || state.cut)) return route.continue();
    if (state.drop) {
      state.drop = false;
      return route.abort();
    }
    // Offline first, so the socket cannot confirm what the lost answer would have said.
    state.cut = false;
    state.offline = true;
    state.lost = (await route.fetch()).status();
    for (const ws of lines) await ws.close();
    lines.clear();
    await route.abort();
  });
  page.on("response", async r => {
    if (r.request().method() !== "GET" || !r.url().includes("/withdraw?")) return;
    const receipt = await r.json().catch(() => ({}));
    if (receipt.withdrawn === true) state.told++;
  });
  await page.addInitScript(({ thread, seed }) => {
    localStorage.open = thread;
    if (seed && !sessionStorage.seeded) localStorage.setItem(seed.key, JSON.stringify(seed.record));
    sessionStorage.seeded = "yes";
  }, { thread, seed });
  await page.goto(server.window + "/#port=" + new URL(server.origin).port + "&token=" + server.token);
  const box = page.locator("main .composer textarea");
  await box.waitFor();
  return {
    context, page, state, box,
    row: text => page.locator("main .row.mine").filter({ hasText: text }),
    /** The unconfirmed messages in storage, as [uuid, text]. */
    outbox: () => page.evaluate(() => Object.keys(localStorage).filter(k => k.startsWith("server-outgoing:")).map(k => {
      const { message } = JSON.parse(localStorage[k]);
      return [message.uuid, message.text];
    })),
    async retry(text) {
      const answer = page.waitForResponse(r => r.url().endsWith("/send") && r.request().method() === "POST");
      await this.row(text).getByRole("button", { name: "Try again", exact: true }).click();
      return (await answer).status();
    },
  };
}

async function takenBackElsewhere(browser, server, thread) {
  const { api } = server;
  const users = async () => (await api("threads/" + thread)).items.filter(i => i.kind === "user");
  const sender = await client(browser, server, thread);
  await sender.row("långsamt").waitFor();
  sender.state.drop = true;
  await sender.box.fill(OTHER);
  await sender.box.press("Enter");
  await sender.row(OTHER).locator(".bad").waitFor();
  await sender.box.fill(TAKEN);
  await sender.page.locator("main .composer input[type=file]").setInputFiles({ name: "a.gif", mimeType: "image/gif", buffer: Buffer.from(images[0].data, "base64") });
  await sender.page.locator("main .composer img").waitFor();
  sender.state.cut = true;
  await sender.box.press("Enter");
  await sender.row(TAKEN).locator(".bad").waitFor();
  assert.equal(sender.state.lost, 200, "The server must have accepted the message");
  const uuid = (await sender.outbox()).find(([, text]) => text === TAKEN)?.[0];
  assert(uuid, "The sender must have saved the message");
  await until("the message is queued", async () => (await users()).some(i => i.uuid === uuid && i.status === "queued"));

  // The box still takes text while offline. The thread itself does not take clicks.
  await sender.box.fill(NEWER);

  const taker = await client(browser, server, thread);
  await taker.row(TAKEN).getByRole("button", { name: "Take back", exact: true }).click();
  await taker.page.waitForFunction(text => document.querySelector("main .composer textarea")?.value === text, TAKEN);
  assert.equal(await taker.page.locator("main .composer img").count(), 1);
  // Its draft is now out of reach for everyone else.
  await taker.context.close();
  assert.equal((await api("threads/" + thread + "/withdraw?uuid=" + uuid)).withdrawn, true);
  assert(!(await users()).some(i => i.text === TAKEN));

  const read = sender.page.waitForResponse(r => r.url().endsWith("/api/threads/" + thread) && r.ok());
  const saved = async () => (await sender.outbox()).some(([id]) => id === uuid);
  sender.state.blind = true;
  sender.state.offline = false;
  await read;
  const lost = sender.page.waitForEvent("requestfailed", r => r.url().endsWith("/send"));
  await sender.row(TAKEN).getByRole("button", { name: "Try again", exact: true }).click();
  await lost;
  await sender.row(TAKEN).locator(".bad").waitFor();
  check(await saved(), "a retry without any answer keeps the message");
  sender.state.blind = false;
  await sender.page.reload();
  await sender.row("långsamt").waitFor();
  await until("withdrawal receipt", () => sender.state.told > 0);
  console.log("info   on opening the thread: withdrawal receipts seen by the sender", sender.state.told);
  const resend = sender.row(TAKEN).getByRole("button", { name: "Send again", exact: true });
  await resend.waitFor({ timeout: 3000 }).catch(() => {});
  check(await resend.count() === 1, "verified withdrawal offers an explicit new send");
  if (await resend.count()) {
    sender.state.blind = true;
    await resend.click();
    await sender.row(TAKEN).locator(".bad").waitFor();
    check(await saved(), "no rotation without a fresh receipt");
    sender.state.blind = false;
    await sender.page.reload();
    await resend.waitFor();
    check(!(await users()).some(i => i.text === TAKEN || i.text === OTHER), "no automatic resend");
    await sender.page.evaluate(() => {
      const save = Storage.prototype.setItem;
      Storage.prototype.setItem = function(key, value) {
        if (key.startsWith("server-outgoing:")) throw new DOMException("Full", "QuotaExceededError");
        return save.call(this, key, value);
      };
    });
    await resend.click();
    await sender.row(TAKEN).getByText(/Could not verify or save/).waitFor();
    assert(await saved());
    await sender.page.reload();
    await resend.waitFor();
    sender.state.drop = true;
    await resend.click();
    await sender.row(TAKEN).getByRole("button", { name: "Try again", exact: true }).waitFor();
    const attempts = (await sender.outbox()).filter(([, text]) => text === TAKEN);
    assert.equal(attempts.length, 1);
    const fresh = attempts[0][0];
    assert.notEqual(fresh, uuid);
    await sender.page.reload();
    await sender.row(TAKEN).locator(".bad").waitFor();
    assert.equal(await sender.retry(TAKEN), 200);
    await until("one new row", async () => (await users()).some(i => i.uuid === fresh));
    await until("confirmed", async () => !(await sender.outbox()).some(([, text]) => text === TAKEN));
    const sent = (await users()).filter(i => i.text === TAKEN);
    assert.equal(sent.length, 1);
    assert.equal(sent[0].images.length, 1);
  }
  check(!await saved(), "old ID does not stay stuck");
  await sender.page.reload();
  await sender.row("långsamt").waitFor();
  check((await sender.box.inputValue()).includes(NEWER), "the newer edit is still in the box");
  check((await sender.outbox()).some(([, text]) => text === OTHER), "the other unsent message is still there");
  check(!(await users()).some(i => i.text === OTHER), "unrelated message never sent");
  await sender.context.close();
}

/** The receipt names an ID, never the content. Here the sender holds words under that ID that no other client has. */
async function reusedId(browser, server, thread) {
  const { api, token } = server;
  const uuid = crypto.randomUUID();
  await api("threads/" + thread + "/send", { uuid, text: "Earlier words", images: [] });
  await api("threads/" + thread + "/withdraw", { uuid });
  const scope = require("node:crypto").createHash("sha256").update(token).digest("hex");
  const seed = { key: "server-outgoing:" + scope + ":" + uuid, record: { thread, message: { uuid, text: REUSED, images, error: null }, at: 1 } };
  const sender = await client(browser, server, thread, seed);
  await sender.row(REUSED).locator(".bad").waitFor();
  await sender.row(REUSED).getByRole("button", {name: "Send again", exact: true}).waitFor();
  assert.equal(await sender.row(REUSED).locator("button img").getAttribute("src"), "data:image/gif;base64," + images[0].data);
  await sleep(500);
  const kept = (await sender.outbox()).some(([, text]) => text === REUSED) || (await sender.box.inputValue()).includes(REUSED);
  check(kept, "words that only the sender has are not removed on the receipt alone");
  await sender.context.close();
}

async function run() {
  const home = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "styr-outbox-withdrawn-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".svg": "image/svg+xml", ".woff2": "font/woff2" };
  const files = require("node:http").createServer((req, res) => {
    const file = path.join(dist, req.url === "/" ? "index.html" : new URL(req.url, "http://x").pathname);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] ?? "application/octet-stream" }).end(fs.readFileSync(file));
  });
  let child, exited, api, browser;
  try {
    await new Promise(resolve => files.listen(0, "127.0.0.1", resolve));
    const window = "http://127.0.0.1:" + files.address().port;
    const env = { ...process.env, HOME: home, USERPROFILE: home, STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: window, STYR_CLAUDE: exe("fake_claude") };
    // At the usual pace the first turn runs until a file named `go` exists, so the follow-up stays queued.
    delete env.FAKE_PACE;
    child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true, env });
    exited = new Promise(resolve => { child.once("exit", resolve); child.once("error", resolve); });
    const file = name => path.join(home, name);
    await until("the server starts", () => fs.existsSync(file("port")) && fs.readFileSync(file("port"), "utf8").trim());
    const origin = "http://127.0.0.1:" + fs.readFileSync(file("port"), "utf8").trim();
    const token = fs.readFileSync(file("token"), "utf8").trim();
    api = async (url, data) => {
      const r = await fetch(origin + "/api/" + url, { method: data ? "POST" : "GET",
        headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
      assert.equal(r.status, 200);
      return r.json();
    };
    await api("trust", { cwd });
    const start = async text => (await api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() })).id;
    const name = process.argv[2] || "chrome";
    const pw = loadPlaywright();
    browser = name === "chrome" ? await pw.chromium.launch({ channel: "chrome" }) : await pw[name].launch();
    const server = { api, origin, token, window };
    await takenBackElsewhere(browser, server, await start("långsamt one"));
    if (!wrong.length) await reusedId(browser, server, await start("långsamt two"));
  } finally {
    await browser?.close();
    if (child) {
      if (api) await api("quit", {}).catch(() => {});
      // Only the process started above, through its own handle.
      if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
      await exited;
    }
    files.close();
    fs.rmSync(home, { recursive: true, force: true });
  }
}

run().then(() => { process.exitCode = wrong.length ? 1 : 0; }, error => {
  // A browser error can contain the address with the key. Report the kind and the failing lines only.
  console.error("Probe did not finish:", error.name, error.code ?? "", "\n" + String(error.stack).split("\n").filter(s => s.includes("outbox-withdrawn.test.cjs:")).join("\n"));
  process.exitCode = 2;
});
