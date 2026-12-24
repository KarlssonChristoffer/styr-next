// Run against a private loopback styrd and fake_claude. Never use an existing server or project.
const select = require("./recovery-options.cjs");
const options = select(process.argv.slice(2), process.env);
if (!options) {
  console.error(select.usage);
  process.exit(2);
}
const { mode, engines } = options;
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const browsers = { chrome: chromium, webkit, firefox };
let windowOrigin;
const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const b = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
const c = "R0lGODlhAQABAIAAAAD/AP///ywAAAAAAQABAAACAUwAOw==";

async function fillSession(page, local = false) {
  await page.evaluate(local => {
    const storage = local ? localStorage : sessionStorage;
    for (let size = 1024 * 1024; size > 0; size = Math.floor(size / 2)) {
      try {
        while (true) storage.setItem("fill-" + storage.length, "x".repeat(size));
      } catch (e) {
        if (e.name !== "QuotaExceededError") throw e;
      }
    }
  }, local);
}

// Incompressible, so a crowded tab cannot avoid the shared reference path.
const noise = new Map();
function noisy(size) {
  if (!noise.has(size)) noise.set(size, Buffer.concat([Buffer.from(c, "base64"), require("node:crypto").randomBytes(size * 1024 * 1024 - 64)]));
  return noise.get(size);
}

async function reloadWhileSaving(page, scenario, id, read) {
  const box = page.locator("main .composer textarea");
  const picker = page.locator("main .composer input[type=file]");
  const picture = page.locator("main .composer img");
  const large = data => ({ name: "large.gif", mimeType: "image/gif", buffer: Buffer.concat([Buffer.from(data, "base64"), Buffer.alloc(2 * 1024 * 1024)]) });
  // Too large for the remaining session quota even when packed.
  const crowding = scenario === "crowded" || scenario === "crowded-staged" ? { ...large(c), buffer: noisy(5) } : large(c);
  const recovers = scenario === "crowded-staged" || scenario === "crowded-private";
  await box.fill("previous");
  if (scenario === "replace") await picker.setInputFiles(large(b));
  await page.waitForFunction(({ id, count }) => Object.keys(localStorage).some(k => {
    if (!k.endsWith(":" + id)) return false;
    const draft = JSON.parse(localStorage[k]);
    return draft.text === "previous" && draft.images.length === count;
  }), { id, count: Number(scenario === "replace") });
  await page.evaluate(id => new Promise(resolve => {
    const key = Object.keys(localStorage).find(k => k.endsWith(":" + id));
    navigator.locks.request(key, () => new Promise(done => { window.release = done; resolve(true); }));
  }), id);
  if (scenario.startsWith("crowded") || scenario === "exhausted") {
    const foreign = "thread-draft:" + "f".repeat(64) + ":" + id;
    const saved = JSON.stringify({ revision: null, text: "Other server", images: [{ media: "image/gif", data: large(b).buffer.toString("base64") }] });
    await page.evaluate(({ foreign, saved }) => sessionStorage.setItem(foreign, saved), { foreign, saved });
    if (scenario === "exhausted") await fillSession(page);
    await box.fill("Latest edit");
    await picker.setInputFiles(crowding);
    await picture.waitFor();
    const warning = page.locator("main .composer [role=alert]");
    for (let i = 0; i < 2; i++) {
      await page.reload();
      await box.waitFor();
      if (recovers) {
        assert.equal(await box.inputValue(), "Latest edit");
        assert(await picture.evaluate((img, expected) => img.src.split(",")[1] === expected, crowding.buffer.toString("base64")));
        assert.equal(await warning.count(), 0);
        assert(await page.evaluate(({ foreign, saved }) => sessionStorage.getItem(foreign) === saved, { foreign, saved }));
        continue;
      }
      assert.equal(await box.inputValue(), "previous");
      assert.equal(await picture.count(), 0);
      assert(await warning.isVisible(), "Show a persistent warning in the affected composer");
      assert.match(await warning.innerText(), /not saved/i);
      assert.equal((await warning.innerText()).includes("Latest edit"), scenario === "crowded");
      assert(await page.locator("main .composer .send").isDisabled());
      await box.press("Enter");
      assert.equal(await box.inputValue(), "previous");
      assert(await page.evaluate(({ foreign, saved }) => sessionStorage.getItem(foreign) === saved, { foreign, saved }));
    }
    if (recovers) {
      assert.equal((await read()).items.some(item => item.text === "previous" || item.text === "Latest edit"), false);
      return;
    }
    await warning.getByRole("button", { name: "Dismiss" }).click();
    await page.reload();
    await box.waitFor();
    assert.equal(await warning.count(), 0);
    assert(await page.evaluate(({ foreign, saved }) => sessionStorage.getItem(foreign) === saved, { foreign, saved }));
    assert.equal((await read()).items.some(item => item.text === "previous" || item.text === "Latest edit"), false);
    assert.equal(await box.inputValue(), "previous");
    return;
  }
  let posts = 0;
  page.on("request", r => { if (r.method() === "POST" && r.url().endsWith("/send")) posts++; });
  if (scenario === "replace") {
    await page.locator(".composer .images button").click();
    await box.fill("replacement");
    await picker.setInputFiles(large(c));
    await picture.waitFor();
  } else {
    await fillSession(page);
    const sent = page.waitForResponse(r => r.url().endsWith("/send") && r.request().method() === "POST");
    await box.press("Enter");
    // The send itself must now wait for the draft lock, even with no checkpoint space.
    assert.equal(posts, 0);
    await page.evaluate(() => window.release());
    assert((await sent).ok());
    assert.equal((await read()).items.filter(i => i.text === "previous").length, 1);
  }
  for (let i = 0; i < 2; i++) {
    await page.reload();
    await box.waitFor();
    assert.equal(await box.inputValue(), scenario === "replace" ? "replacement" : "");
    if (scenario === "replace") {
      assert(await picture.evaluate((img, expected) => img.src.split(",")[1] === expected, large(c).buffer.toString("base64")));
    }
    assert.equal(posts, Number(scenario === "full"));
  }
}

async function probe(browser, scenario, origin, token, api, cwd) {
  const context = await browser.newContext();
  const page = await context.newPage();
  page.setDefaultTimeout(9000);
  const errors = [];
  page.on("pageerror", e => errors.push(e.name));
  const post = (url, text, images = []) => api(url, { cwd, text, images, uuid: crypto.randomUUID() });
  const { id } = await post("threads", "långsamt " + scenario);
  const thread = "threads/" + id;
  await post(thread + "/send", "B", [{ media: "image/gif", data: b }]);
  await serve(context, [origin]);
  await page.addInitScript(({ id, scenario }) => {
    localStorage.open = id;
    // Without IndexedDB a 5 MiB image cannot fit, but a packed 2 MiB one can.
    // With staging, the same session quota must retain the exact large image.
    if (scenario === "crowded" || scenario === "crowded-private") Object.defineProperty(window, "indexedDB", { value: undefined });
    const fetch = window.fetch.bind(window);
    window.fetch = async (...args) => {
      if (scenario === "older" && String(args[0]).includes("/withdraw?")) return new Response("", { status: 405 });
      if (!String(args[0]).endsWith("/withdraw")) return fetch(...args);
      window.attempts = (window.attempts || 0) + 1;
      if (scenario === "refused") return new Response("{}", { status: 400 });
      const response = await fetch(...args);
      window.committed = response.ok;
      if (scenario === "lost") throw Error("lost receipt");
      if (["reload", "switch", "stale"].includes(scenario)) await new Promise(resolve => window.release = resolve);
      return response;
    };
  }, { id, scenario });
  await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
  const box = page.locator("main .composer textarea");
  const pictures = page.locator("main .composer img");
  const take = page.getByRole("button", { name: "Take back", exact: true });
  await take.waitFor();
  if (["replace", "full", "crowded", "crowded-private", "crowded-staged", "exhausted"].includes(scenario)) {
    await reloadWhileSaving(page, scenario, id, () => api(thread));
    assert.deepEqual(errors, []);
    await context.close();
    return;
  }
  await box.fill("C");
  await page.locator("main .composer input[type=file]").setInputFiles({ name: "c.gif", mimeType: "image/gif", buffer: Buffer.from(c, "base64") });
  await pictures.first().waitFor();
  if (scenario === "quota") await page.evaluate(() => {
    Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };
  });
  let stale;
  if (scenario === "stale") {
    await page.waitForFunction(() => Object.keys(localStorage).some(k => k.startsWith("thread-draft:") && JSON.parse(localStorage[k]).images.length));
    stale = await context.newPage();
    await stale.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
    await stale.waitForFunction(() => document.querySelector("main .composer textarea")?.value === "C");
  }
  await take.click();
  const rejected = ["refused", "quota", "older"].includes(scenario);
  if (rejected) {
    await page.locator("nav .toast").waitFor();
    assert.equal(await page.evaluate(() => window.attempts || 0), scenario === "refused" ? 1 : 0);
  } else {
    await page.waitForFunction(() => window.committed);
    if (stale) {
      await stale.locator("main .composer textarea").fill("stale edit");
      await stale.locator(".composer [role=alert]").filter({ hasText: "another window" }).waitFor();
      await stale.waitForFunction(() => Object.keys(sessionStorage).some(k => k.includes(":copy:") && JSON.parse(sessionStorage[k]).text === "stale edit"));
      await stale.close();
    }
    if (scenario === "switch") {
      await page.locator("button.new").click();
      await page.locator("div.new").waitFor();
      await page.evaluate(() => window.release());
      assert.equal(await box.inputValue(), "");
      await page.locator("button.thread").filter({ hasText: scenario }).first().click();
    }
  }
  const expected = rejected ? "C" : "B\nC";
  for (let i = 0; i < 3; i++) {
    if (i || stale || scenario === "reload") await page.reload();
    await page.waitForFunction(text => document.querySelector("main .composer textarea")?.value === text, expected);
    assert.deepEqual(await pictures.evaluateAll(all => all.map(img => img.src.split(",")[1])), rejected ? [c] : [b, c]);
    const users = (await api(thread)).items.filter(i => i.kind === "user");
    assert.equal(users.length, rejected ? 2 : 1);
    assert.equal(users.filter(i => i.text === "B").length, Number(rejected));
  }
  assert.deepEqual(errors, []);
  await context.close();
}

async function serve(context, origins) {
  await context.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.protocol === "blob:") return route.continue();
    if (origins.includes(url.origin) && url.pathname.startsWith("/api/")) return route.continue();
    if (url.origin !== windowOrigin) return route.abort();
    if (url.pathname === "/") return route.continue();
    const file = path.join("app/dist", url.pathname);
    if (!fs.existsSync(file)) return route.abort();
    return route.fulfill({ path: file });
  });
}

async function outbox(browser, a, other, id) {
  const context = await browser.newContext();
  const thread = "threads/" + id;
  const uuid = crypto.randomUUID();
  const privateText = "private A " + uuid;
  const legacy = JSON.stringify({ thread: id, message: { uuid, text: "unknown owner", images: [] } });
  let attempts = 0;
  let retry = false;
  await serve(context, [a.origin, other.origin]);
  await context.route("**/send", route => {
    attempts++;
    if (retry && new URL(route.request().url()).origin === a.origin) return route.fallback();
    return route.abort();
  });
  async function open(server) {
    const page = await context.newPage();
    page.setDefaultTimeout(9000);
    await page.addInitScript(({ id, uuid }) => {
      localStorage.open = id;
      crypto.randomUUID = () => uuid;
    }, { id, uuid });
    await page.goto(windowOrigin + "/#port=" + new URL(server.origin).port + "&token=" + server.token);
    await page.getByText("shared thread", { exact: true }).last().waitFor();
    await page.locator("main .composer textarea").waitFor();
    return page;
  }
  async function fail(page, text, gif) {
    await page.locator("main .composer textarea").fill(text);
    await page.locator("main .composer input[type=file]").setInputFiles({ name: "test.gif", mimeType: "image/gif", buffer: Buffer.from(gif, "base64") });
    await page.locator("main .composer img").waitFor();
    await page.locator("main button.send").click();
    await page.locator(".row.mine .bad").waitFor();
  }
  const first = await open(a);
  await fail(first, privateText, b);
  await first.close();
  const second = await open(other);
  assert.equal(await second.locator(".row.mine .bad").count(), 0);
  assert.equal(await second.getByText(privateText).count(), 0);
  assert.equal(await second.locator(".row.mine img").count(), 0);
  await second.evaluate(({ uuid, legacy }) => localStorage.setItem("outgoing:" + uuid, legacy), { uuid, legacy });
  await fail(second, "private B", c);
  await second.close();
  const again = await open(other);
  assert.equal(await again.locator(".row.mine .bad").count(), 1);
  await again.getByText("private B", { exact: true }).waitFor();
  await again.getByRole("button", { name: "Remove", exact: true }).click();
  await again.reload();
  await again.locator("main .composer textarea").waitFor();
  assert.equal(await again.locator(".row.mine .bad").count(), 0);
  await again.close();
  const back = await open(a);
  await back.getByText(privateText, { exact: true }).waitFor();
  assert.equal(await back.locator(".row.mine").filter({ hasText: privateText }).locator("button img").getAttribute("src"), "data:image/gif;base64," + b);
  assert.equal(await back.getByText("unknown owner").count(), 0);
  assert.equal(await back.evaluate(uuid => localStorage.getItem("outgoing:" + uuid), uuid), legacy);
  assert.equal(attempts, 2);
  const copies = async server => (await server.api(thread)).items.filter(i => i.uuid === uuid);
  for (const server of [a, other]) assert.equal((await copies(server)).length, 0);

  retry = true;
  const response = back.waitForResponse(r => r.url().endsWith("/send") && r.request().method() === "POST");
  await back.getByRole("button", { name: "Try again", exact: true }).click();
  assert.equal((await response).status(), 200);
  await back.waitForFunction(() => !Object.keys(localStorage).some(k => k.startsWith("server-outgoing:")));
  await back.reload();
  await back.getByText(privateText, { exact: true }).waitFor();
  assert.equal(await back.locator(".row.mine .bad").count(), 0);
  assert.equal(await back.evaluate(uuid => localStorage.getItem("outgoing:" + uuid), uuid), legacy);
  assert.equal(attempts, 3);
  assert.equal((await copies(other)).length, 0);
  const sent = await copies(a);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].text, privateText);
  await checkPicture(a, sent[0], b);
  await context.close();
}

async function checkPicture(server, message, expected) {
  assert.equal(message.images.length, 1);
  const image = await fetch(server.origin + "/api/images/" + message.images[0], { headers: { authorization: "Bearer " + server.token } });
  assert.equal(image.status, 200);
  assert.equal(image.headers.get("content-type"), "image/gif");
  assert.equal(Buffer.from(await image.arrayBuffer()).toString("base64"), expected);
}

// Lose history on reconnect, then fail one answer before delivery and one after acceptance.
async function decisionFailures(a, b, api, id, nextQuestion) {
  const thread = "threads/" + id;
  const questions = async () => (await api(thread)).items.filter(i => i.kind === "ask");
  const unavailable = (route, error) => route.fulfill({
    status: 503, headers: { "Access-Control-Allow-Origin": windowOrigin }, json: { error },
  });
  const posts = [];
  let accepted;
  await a.route("**/answer", async route => {
    const request = route.request();
    if (request.method() !== "POST") return route.fallback();
    const { request: decision, choice } = request.postDataJSON();
    posts.push({ path: new URL(request.url()).pathname, decision, choice });
    if (posts.length === 2 && choice === "deny") accepted = (await route.fetch()).status();
    await unavailable(route, "Decision unavailable: " + choice);
  });

  // Keep the old question on screen until the connection breaks. The other window
  // then moves the agent to a new question using the very same engine request ID.
  const history = "**/api/" + thread;
  let reads = 0;
  await a.route(history, route => route.request().method() === "GET" ? unavailable(route, "History unavailable " + ++reads) : route.fallback());
  await a.evaluate(() => window.testSocket.close());
  const refresh = a.getByRole("button", { name: "Refresh history" });
  await refresh.waitFor();
  await nextQuestion();
  // The new item triggers one automatic reread. Wait until it has failed too.
  await a.getByText("History unavailable 2", { exact: true }).waitFor();
  assert.equal(await a.locator("main .ask").count(), 0);
  await a.keyboard.press("Enter");
  const [first, second] = await questions();
  assert.equal(first.status, "denied");
  assert.equal(second.status, "open");
  assert.notEqual(first.request, second.request);
  assert.equal(posts.length, 0);

  await a.unroute(history);
  await refresh.click();
  await a.locator("main .ask").filter({ hasText: "echo SECOND" }).waitFor();
  await sleep(500); // Ask ignores clicks during the first 400 ms of a new card.
  const target = { path: "/api/" + thread + "/v1/answer", decision: second.request };
  async function answer(name) {
    const response = a.waitForResponse(r => r.url().endsWith("/answer") && r.request().method() === "POST");
    await a.getByRole("button", { name }).click();
    assert.equal((await response).status(), 503);
  }
  await answer(/^Allow once/);
  await a.getByText("Decision unavailable: allow", { exact: true }).waitFor();
  assert.deepEqual(posts, [{ ...target, choice: "allow" }]);
  assert.equal((await questions())[1].status, "open");

  // Only a new, explicit click can send another answer. This time lose the success response.
  await answer(/^Deny command/);
  await a.getByText("Decision unavailable: deny", { exact: true }).waitFor();
  assert.equal(accepted, 200);
  for (const page of [a, b]) await page.getByText("[deny]", { exact: true }).nth(1).waitFor();
  await a.reload();
  await a.getByText("[deny]", { exact: true }).nth(1).waitFor();
  assert.equal(await a.locator("main .ask").count(), 0);
  assert.deepEqual(posts, [{ ...target, choice: "allow" }, { ...target, choice: "deny" }]);
  assert.deepEqual((await questions()).map(q => q.status), ["denied", "denied"]);
}

// Two real windows. The first approval reaches the server only after the second question opens.
async function decisions(browser, { origin, token, api }, cwd, failures = false) {
  const { id } = await api("threads", { cwd, text: "one id: ask echo FIRST, read", images: [], uuid: crypto.randomUUID() });
  const context = await browser.newContext();
  let release;
  const gate = new Promise(resolve => release = resolve);
  try {
    await serve(context, [origin]);
    async function open(thread = id) {
      const page = await context.newPage();
      if (failures) await page.addInitScript(() => {
        window.WebSocket = class extends WebSocket {
          constructor(...args) { super(...args); window.testSocket = this; }
        };
      });
      await page.addInitScript(id => localStorage.open = id, thread);
      await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
      await page.locator("main .ask").filter({ hasText: "echo FIRST" }).waitFor();
      return page;
    }
    const [a, b] = await Promise.all([open(), open()]);
    await sleep(500);
    // The agent reuses its request ID only after reading a later message. A tool result alone is not a receipt.
    async function nextQuestion() {
      await b.getByRole("button", { name: /^Deny command/ }).click();
      await b.getByText("[deny]", { exact: true }).waitFor();
      const uuid = crypto.randomUUID();
      await api("threads/" + id + "/send", { uuid, text: "one id: ask echo SECOND, read", images: [] });
      await b.locator("main .ask").filter({ hasText: "echo SECOND" }).waitFor();
      const { items } = await api("threads/" + id);
      assert.equal(items.find(i => i.uuid === uuid)?.status, "read");
    }
    if (failures) return await decisionFailures(a, b, api, id, nextQuestion);
    await a.route("**/answer", async route => { await gate; await route.fallback(); });
    const posted = a.waitForRequest("**/answer");
    await a.getByRole("button", { name: /^Allow once/ }).click();
    await posted;
    await nextQuestion();
    const result = a.waitForResponse(r => r.url().endsWith("/answer") && r.request().method() === "POST");
    release();
    assert.equal((await result).status(), 400);
    const questions = (await api("threads/" + id)).items.filter(i => i.kind === "ask");
    assert.deepEqual(questions.map(q => q.status), ["denied", "open"]);
    assert.notEqual(questions[0].request, questions[1].request);
    await sleep(500);
    await b.getByRole("button", { name: /^Deny command/ }).click();
    await b.getByText("[deny]", { exact: true }).nth(1).waitFor();

    // Same request ID without a later message. The agent reports the refusal, but the next question stays unavailable.
    const unsafe = await api("threads", { cwd, text: "reuse request", images: [], uuid: crypto.randomUUID() });
    const page = await open(unsafe.id);
    await sleep(500);
    await page.getByRole("button", { name: /^Deny command/ }).click();
    await page.locator("main .error").filter({ hasText: "reused a request ID" }).waitFor();
    assert.equal(await page.locator("main .ask").count(), 0);
    const { items } = await api("threads/" + unsafe.id);
    assert.deepEqual(items.filter(i => i.kind === "ask").map(q => q.status), ["denied"]);
  } finally {
    release();
    await context.close();
  }
}

// Two commands with one engine tool ID but distinct questions. The first success arrives twice.
async function replayedResult(browser, server, cwd) {
  const { origin, token, api } = server;
  const text = "shared tool: +echo FIRST;?echo FIRST;-passed;+echo SECOND;?echo SECOND;-passed;!failed";
  const { id } = await api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() });
  const context = await browser.newContext();
  try {
    await serve(context, [origin]);
    const page = await context.newPage();
    await page.addInitScript(id => localStorage.open = id, id);
    await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
    for (const [command, name] of [["echo FIRST", /^Allow once/], ["echo SECOND", /^Deny command/]]) {
      await page.locator("main .ask").filter({ hasText: command }).waitFor();
      await sleep(500);
      await page.getByRole("button", { name }).click();
    }
    await page.getByText("steps done", { exact: true }).waitFor();
    const items = (await api("threads/" + id)).items;
    assert.deepEqual(items.filter(i => i.kind === "ask").map(q => q.status), ["allowed", "denied"]);
    const summary = page.locator("main .row.tools .sum");
    await summary.waitFor();
    const words = await summary.innerText();
    assert.match(words, /you allowed 1[\s\S]*you denied 1[\s\S]*1 outcome unknown/);
    assert.doesNotMatch(words, /passed|Ran 2 commands/);
    await summary.click();
    const rows = await page.locator("main .row.tools .line").allInnerTexts();
    assert.equal(rows.length, 2);
    assert.match(rows[0], /FIRST[\s\S]*you allowed[\s\S]*passed/);
    assert.match(rows[1], /SECOND[\s\S]*outcome unknown[\s\S]*you denied/);
    assert.doesNotMatch(rows[1], /passed|Ran/);
  } finally { await context.close(); }
}

async function compareServers(home, a, cwd) {
  const { DatabaseSync, backup } = require("node:sqlite");
  const { id } = await a.api("threads", { cwd, text: "shared thread", images: [], uuid: crypto.randomUUID() });
  const copy = path.join(home, "other");
  fs.mkdirSync(copy);
  const db = new DatabaseSync(path.join(home, "styr.db"), { readOnly: true });
  try { await backup(db, path.join(copy, "styr.db")); } finally { db.close(); }
  await withServer(copy, async other => {
    assert.ok(other.token !== a.token);
    for (const name of engines) {
      const engine = browsers[name];
      const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
      try { await outbox(browser, a, other, id); console.log(name, "outbox"); }
      finally { await browser.close(); }
    }
  });
}

// The server takes the first message, but its answer never arrives. Then the window is reloaded, or both start again.
async function firstMessage(browser, home, cwd, { restart = false, change, withdraw = false, concurrent = false, resent = false, replaced = false }) {
  // "egen tur" queues the first message until another client takes it back.
  const text = withdraw ? "egen tur" : "first message";
  let original, other;
  const live = concurrent === "live";
  const context = await browser.newContext();
  const posts = [];
  let lose = true;
  const record = async route => {
    if (route.request().method() !== "POST") return route.fallback();
    posts.push(route.request().postDataJSON());
    if (!lose) return route.continue();
    const response = await route.fetch();
    assert.equal(response.status(), 200);
    original = (await response.json()).id;
    await route.abort();
  };
  const open = async (page, { origin, token }) => {
    await page.goto("about:blank");
    await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
    await page.locator("main .composer textarea").waitFor();
  };
  const messages = async (server, id) => (await server.api("threads/" + id)).items.filter(i => i.kind === "user");
  const checkMessage = async (server, id, uuid, expected) => {
    const sent = await messages(server, id);
    assert.equal(sent.length, 1);
    assert.ok(uuid);
    assert.equal(sent[0].uuid, uuid);
    assert.equal(sent[0].text, expected);
    await checkPicture(server, sent[0], b);
  };
  const answered = async (api, count) => {
    for (let i = 0; i < 200; i++) {
      const { threads } = await api("state");
      if (threads.length === count && threads.every(t => t.state === "idle")) return;
      await sleep(50);
    }
    assert.fail("The threads never became idle");
  };
  const page = await context.newPage();
  page.setDefaultTimeout(9000);
  const box = page.locator("main .composer textarea");
  const picture = page.locator("main .composer img");
  let extra = 0;
  page.on("request", r => {
    if (r.method() === "POST" && /\/(send|again)$/.test(r.url())) extra++;
  });
  async function editOther(text, gif) {
    await other.locator("main .composer textarea").fill(text);
    if (gif) {
      if (await other.locator("main .composer img").count()) await other.getByRole("button", { name: "Remove image" }).click();
      await other.locator("main .composer input[type=file]").setInputFiles({ name: "other.gif", mimeType: "image/gif", buffer: Buffer.from(gif, "base64") });
    }
    await other.waitForFunction(({ id, text, gif }) => Object.keys(localStorage).some(key => {
      if (!key.endsWith(":" + id)) return false;
      const saved = JSON.parse(localStorage[key]);
      return saved.text === text && (!gif || saved.images[0]?.data === gif);
    }), { id: original, text, gif });
  }
  const first = async server => {
    await server.api("trust", { cwd });
    await serve(context, [server.origin]);
    await context.route("**/api/threads", record);
    await page.addInitScript(cwd => { localStorage.folder ??= cwd; }, cwd);
    await open(page, server);
    await box.fill(text);
    await page.locator("main .composer input[type=file]").setInputFiles({ name: "b.gif", mimeType: "image/gif", buffer: Buffer.from(b, "base64") });
    await picture.waitFor();
    await page.locator("main button.send:enabled").click();
    await page.locator("nav .toast").filter({ hasText: "not responding" }).waitFor();
    await checkMessage(server, original, posts[0].uuid, text);
    if (withdraw) {
      const thread = "threads/" + original;
      const { uuid } = posts[0];
      if (resent || replaced) return; // Closing the server leaves the message unread, so it can be sent again.
      await server.api(thread + "/withdraw", { uuid });
      assert.equal((await messages(server, original)).length, 0);
    } else await answered(server.api, 1);
    if (concurrent) {
      other = await context.newPage();
      await open(other, server);
      await other.locator("nav button.thread").first().click();
      await other.locator("main .row.mine").first().waitFor();
      await editOther("existing draft", live ? b : null);
      if (!live) await other.close();
      await page.locator("nav button.new").click();
    }
  };
  // Window B takes the message back and sends it, a third client withdraws that send, and B sends it once more.
  const resendInOther = async server => {
    other = await context.newPage();
    other.setDefaultTimeout(9000);
    // Both ways B could hear of its send are lost.
    let cut = false;
    await other.routeWebSocket("**/ws", ws => {
      const real = ws.connectToServer();
      real.onMessage(m => { if (!cut) ws.send(m); });
    });
    await open(other, server);
    await other.locator("nav button.thread").first().click();
    const action = name => other.getByRole("button", { name, exact: true });
    await action("Move to draft").click(); // The name of Take back after a restart.
    await other.waitForFunction(t => document.querySelector("main .composer textarea")?.value === t, text);
    assert.equal((await messages(server, original)).length, 0);
    await other.route("**/send", async route => {
      cut = true;
      assert.equal((await route.fetch()).status(), 200);
      await route.abort();
    }, { times: 1 });
    const lost = other.waitForEvent("requestfailed", r => r.url().endsWith("/send"));
    await other.locator("main button.send:enabled").click();
    await lost;
    const [sent] = await messages(server, original);
    await checkMessage(server, original, sent.uuid, text);
    await server.api("threads/" + original + "/withdraw", { uuid: sent.uuid });
    assert.equal((await messages(server, original)).length, 0);
    cut = false;
    await other.reload();
    const accepted = other.waitForResponse(r => r.url().endsWith("/send") && r.request().method() === "POST");
    await action("Send again").click();
    assert.equal((await accepted).status(), 200);
    const [last] = await messages(server, original);
    assert.equal(new Set([posts[0].uuid, sent.uuid, last.uuid]).size, 3);
    await checkMessage(server, original, last.uuid, text);
    return last.uuid;
  };
  // A cannot know that B's message is its own. It must say so, keep the draft and send only when told again.
  const checkResent = async (server, uuid) => {
    const untouched = async () => {
      await page.locator("main button.send:enabled").waitFor();
      assert.equal(await box.inputValue(), text);
      assert.equal(await picture.getAttribute("src"), "data:image/gif;base64," + b);
      await checkMessage(server, original, uuid, text);
      assert.equal((await server.api("state")).threads.length, 1);
    };
    for (const count of [2, 3]) {
      await page.locator("main button.send:enabled").click();
      await page.locator("nav .toast").filter({ hasText: "taken back" }).waitFor();
      const words = await page.locator("nav .toast").innerText();
      assert.match(words, /may include it[\s\S]*Nothing was sent now[\s\S]*Check that thread first/);
      assert.equal(posts.length, count);
      assert.equal(posts.at(-1).uuid, posts[0].uuid);
      await untouched();
      // The warning must come back after a reload, also when the message was tried before it.
      if (count === 3) break;
      await page.reload();
      await page.locator("nav button.new").click();
      await untouched();
    }
    // The way on: the user has been told and presses Send once more.
    await page.locator("main button.send").click();
    await page.locator("main .row.mine").getByText(text, { exact: true }).waitFor();
    assert.equal(posts.length, 4);
    assert.notEqual(posts[3].uuid, posts[0].uuid);
    const current = await page.evaluate(() => localStorage.open);
    assert.notEqual(current, original);
    await checkMessage(server, current, posts[3].uuid, text);
    await checkMessage(server, original, uuid, text);
    assert.equal((await server.api("state")).threads.length, 2);
    assert.equal(extra, 0, "No automatic send or retry");
  };
  const again = async server => {
    const last = resent && await resendInOther(server);
    if (replaced) {
      // Another client sends the unread message again in its thread, which gives it a new ID, and then takes that one back.
      const thread = "threads/" + original;
      const { uuid } = posts[0];
      await server.api(thread + "/again", { uuid, confirm_uncertain: true });
      const { withdrawn, replacement } = await server.api(thread + "/withdraw?uuid=" + uuid);
      assert.equal(withdrawn, false);
      assert.notEqual(replacement, uuid);
      await checkMessage(server, original, replacement, text);
      await server.api(thread + "/withdraw", { uuid: replacement });
      assert.equal((await messages(server, original)).length, 0);
    }
    if (restart) await open(page, server);
    else await page.reload();
    // Both windows remember the open thread in the same place.
    if (resent) await page.locator("nav button.new").click();
    await page.waitForFunction(value => document.querySelector("main .composer textarea")?.value === value, text);
    assert.equal(await picture.getAttribute("src"), "data:image/gif;base64," + b);
    await page.locator("main button.send:enabled").waitFor();
    await sleep(300);
    assert.equal(posts.length, 1, "Nothing is sent again by itself");
    lose = false;
    if (resent) return checkResent(server, last);
    if (change) await box.fill(change);
    if (concurrent) {
      // Hold the real receipt until a second, independent draft is complete.
      await page.route("**/api/threads", async route => {
        if (route.request().method() !== "POST") return route.fallback();
        posts.push(route.request().postDataJSON());
        const response = await route.fetch();
        if (live) await editOther("newer draft", c);
        await box.fill("next draft");
        await page.locator("main .composer input[type=file]").setInputFiles({ name: "next.gif", mimeType: "image/gif", buffer: Buffer.from(c, "base64") });
        await picture.waitFor();
        await route.fulfill({ response });
      });
    }
    await page.locator("main button.send:enabled").click();
    if (withdraw) {
      await page.locator("nav .toast").filter({ hasText: "already took this message back" }).waitFor();
      await page.locator("main button.send:enabled").waitFor();
      assert.equal(await box.inputValue(), text);
      assert.equal(await picture.getAttribute("src"), "data:image/gif;base64," + b);
      assert.equal(posts.length, 2);
      assert.equal(posts[1].uuid, posts[0].uuid);
      assert.equal((await messages(server, original)).length, 0);
      await page.locator("main button.send").click();
    }
    await page.locator("main .row.mine").getByText(change ?? text, { exact: true }).waitFor();
    assert.equal(posts.length, withdraw ? 3 : 2);
    const fresh = !!change || withdraw;
    const current = await page.evaluate(() => localStorage.open);
    assert.equal(posts[0].uuid === posts.at(-1).uuid, !fresh, "Only an unchanged retry keeps its message ID");
    assert.equal(current === original, !fresh);
    if (!withdraw) await answered(server.api, change ? 2 : 1);
    assert.equal((await server.api("state")).threads.length, fresh ? 2 : 1);
    await checkMessage(server, current, posts.at(-1).uuid, change ?? text);
    if (change) await checkMessage(server, original, posts[0].uuid, text);
    if (withdraw) assert.equal((await messages(server, original)).length, 0);
    if (concurrent) {
      if (live) {
        // Both windows are still open. Neither Enter nor the button may submit the older copy.
        assert.equal(await box.inputValue(), "existing draft");
        assert.equal(await picture.getAttribute("src"), "data:image/gif;base64," + b);
        assert(await page.locator("main button.send").isDisabled());
        await page.locator("main .composer [role=alert]").filter({ hasText: "another window" }).waitFor();
        await box.press("Enter");
        assert.equal(await box.inputValue(), "existing draft");
        assert.equal(await other.locator("main .composer textarea").inputValue(), "newer draft");
        assert(await other.locator("main button.send").isEnabled());
      }
      await page.reload();
      await page.locator("main .row.mine").first().waitFor();
      assert.equal(await box.inputValue(), live ? "newer draft" : "existing draft");
      if (live) {
        assert.equal(await picture.getAttribute("src"), "data:image/gif;base64," + c);
        assert(await page.locator("main button.send").isEnabled());
      } else assert.equal(await picture.count(), 0);
      await page.locator("nav button.new").click();
      await picture.waitFor();
      assert.equal(await box.inputValue(), "next draft");
      assert.equal(await picture.getAttribute("src"), "data:image/gif;base64," + c);
      assert.equal(posts.length, 2);
    } else await page.waitForFunction(() => !Object.keys(localStorage).some(k => k.startsWith("thread-draft:")));
    assert.equal(extra, 0, "No automatic send or retry");
  };
  try {
    if (restart) {
      await withServer(home, first);
      fs.rmSync(path.join(home, "port"), { force: true });
      await withServer(home, async server => {
        await serve(context, [server.origin]);
        await context.route("**/api/threads", record);
        await again(server);
      });
    } else await withServer(home, async server => { await first(server); await again(server); });
  } finally { await context.close(); }
}

async function pictureKeys(page, token, seed = false) {
  const scope = require("node:crypto").createHash("sha256").update(token).digest("hex");
  return page.evaluate(({ scope, seed }) => new Promise((resolve, reject) => {
    const open = indexedDB.open("styr-pictures:" + scope);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const tx = open.result.transaction("pictures", seed ? "readwrite" : "readonly");
      const store = tx.objectStore("pictures");
      if (seed) store.add("unused", "collection-control");
      const keys = store.getAllKeys();
      tx.oncomplete = () => { open.result.close(); resolve(keys.result); };
      tx.onabort = () => reject(tx.error);
    };
  }), { scope, seed });
}

// At quota a tab keeps each picture it referenced for a possible duplicate.
// Everything else should be collected when the sole tab reloads.
async function checkCollected(page, token, kept = 0) {
  assert.equal((await pictureKeys(page, token)).length, kept, "Retained pictures");
  assert.equal(await page.evaluate(() => Object.keys(localStorage).filter(k => k.includes(":picture-pin:")).length), kept, "Retained pins");
}

// Two pages share a real origin, server, draft storage and Web Locks.
async function competingDrafts(browser, { origin, token, api }, cwd, scenario) {
  const context = await browser.newContext();
  try {
    const first = scenario === "first" || scenario === "receipt";
    const { id } = first ? { id: "new" } : await api("threads", { cwd, text: "initial", images: [], uuid: crypto.randomUUID() });
    await serve(context, [origin]);
    let posts = 0;
    const attempts = new Set();
    context.on("request", r => {
      if (r.method() !== "POST" || !r.url().endsWith(first ? "/api/threads" : "/send")) return;
      posts++;
      attempts.add(r.postDataJSON().uuid);
    });
    async function checkHistory(expected) {
      for (let i = 0; i < 80; i++) {
        const rows = (await api("threads/" + id)).items.filter(i => i.kind === "user").map(i => i.text);
        if (rows.length >= expected.length) return assert.deepEqual(rows, expected);
        await sleep(25);
      }
      assert.fail("Message never reached the server");
    }
    const box = page => page.locator("main .composer textarea");
    const saved = (page, text) => page.waitForFunction(({ id, text }) =>
      Object.keys(localStorage).some(k => k.endsWith(":" + id) && JSON.parse(localStorage[k]).text === text), { id, text });
    async function open() {
      const page = await context.newPage();
      page.setDefaultTimeout(5000);
      await page.addInitScript(id => {
        if (id !== "new") localStorage.open = id;
        window.addEventListener("storage", e => { if (window.delayNotice) e.stopImmediatePropagation(); }, true);
      }, id);
      await page.addInitScript(cwd => localStorage.folder = cwd, cwd);
      await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
      if (first) {
        await page.locator("nav button.new").click();
        await box(page).waitFor();
      } else await page.locator("main .row.mine").first().waitFor();
      return page;
    }
    const a = await open();
    await box(a).fill("shared");
    await saved(a, "shared");
    if (scenario === "receipt") {
      // Opening the same pending draft is a read. It must not invalidate the sender's receipt.
      let release, accepted;
      const hold = new Promise(resolve => release = resolve);
      const ready = new Promise(resolve => accepted = resolve);
      await a.route("**/api/threads", async route => {
        if (route.request().method() !== "POST") return route.fallback();
        const response = await route.fetch();
        accepted();
        await hold;
        await route.fulfill({ response });
      });
      await a.locator("main button.send:enabled").click();
      await ready;
      try {
        const observer = await open();
        assert.equal(await box(observer).inputValue(), "shared");
        await box(a).fill("next after receipt");
        await saved(a, "next after receipt");
      } finally { release(); }
      await a.locator("main .row.mine").first().waitFor();
      await a.reload();
      await a.locator("main .row.mine").first().waitFor();
      assert.equal(await box(a).inputValue(), "next after receipt");
      await a.locator("nav button.new").click();
      assert.equal(await box(a).inputValue(), "");
      assert.equal(posts, 1);
      return;
    }
    const other = await open();
    assert.equal(await box(other).inputValue(), "shared");
    // Make the collector the sole Styr document before returning to the
    // original history entry. A new tab can inherit storage without its lock.
    async function away(clone) {
      let duplicate;
      if (clone) {
        const popup = a.waitForEvent("popup");
        await a.evaluate(() => { window.open("about:blank", "_blank"); });
        duplicate = await popup;
      }
      await a.goto("about:blank");
      if (duplicate) {
        await duplicate.goto(windowOrigin);
        await duplicate.locator(".recovery img").waitFor();
        await duplicate.getByRole("button", { name: "Dismiss local copy" }).click();
        await duplicate.close();
      }
      // Space can return while the original is away. Force real collection,
      // not just a successful reload with collection suspended at quota.
      if (!clone) await other.evaluate(() => Object.keys(localStorage)
        .filter(k => k.startsWith("fill-")).forEach(k => localStorage.removeItem(k)));
      const before = await pictureKeys(other, token, true);
      assert(before.includes("collection-control"));
      await other.reload();
      await box(other).waitFor();
      const after = await pictureKeys(other, token);
      assert(!after.includes("collection-control"), "The other tab must actually collect unused pictures");
      await a.goBack();
      await box(a).waitFor();
    }
    if (scenario === "resaved" || scenario === "full-3" || scenario === "full-5") {
      const key = await a.evaluate(id => Object.keys(localStorage).find(k => k.endsWith(":" + id)), id);
      const resume = scenario === "resaved";
      const image = size => noisy(size);
      await a.evaluate(({ key, resume, data }) => {
        sessionStorage.setItem(key, JSON.stringify({
          revision: resume ? JSON.parse(localStorage[key]).revision : "older",
          text: "earlier interruption", images: resume ? [] : [{media:"image/gif", data}]
        }));
      }, { key, resume, data: resume ? "" : image(3).toString("base64") });
      await fillSession(a, true);
      await a.reload();
      await box(a).waitFor();
      if (resume) {
        await a.getByText("Draft not saved", { exact: true }).waitFor();
        await a.evaluate(() => Object.keys(localStorage).filter(k => k.startsWith("fill-")).forEach(k => localStorage.removeItem(k)));
        await box(a).fill("finished after freeing space");
        await saved(a, "finished after freeing space");
        await box(a).press("Enter");
        await checkHistory(["initial", "finished after freeing space"]);
        await a.reload();
        await box(a).waitFor();
        assert.equal(await a.locator(".recovery pre").count(), 0, "Sent edits must retire the resumed checkpoint");
        assert.equal(await box(a).inputValue(), "");
        assert.equal(posts, 1);
      } else {
        await a.locator(".recovery img").waitFor();
        const bytes = image(Number(scenario.at(-1)));
        await box(a).fill("second interruption");
        await a.locator("main .composer input[type=file]").setInputFiles({ name: "new.gif", mimeType: "image/gif", buffer: bytes });
        await a.locator(".images img").waitFor();
        await a.getByText("Draft not saved", { exact: true }).waitFor();
        await away(false);
        const copy = text => a.locator(".recovery").filter({hasText: text});
        assert.equal(await copy("second interruption").count(), 1, "Keep second text even at quota");
        for (const [label, expected] of [["earlier interruption", image(3)], ["second interruption", bytes]]) {
          assert.equal(await copy(label).locator("img").count(), 1, "Missing " + label);
          assert(await copy(label).locator("img").evaluate((el, data) => el.src.endsWith(data), expected.toString("base64")));
        }
        assert.equal(await box(a).inputValue(), "shared");
        assert(await a.locator("main button.send").isDisabled());
        assert.equal(posts, 0);
        await other.close();
        for (const label of ["earlier interruption", "second interruption"]) {
          await copy(label).getByRole("button", { name: "Dismiss local copy" }).click();
        }
        await a.reload();
        await box(a).waitFor();
        await checkCollected(a, token, 1);
      }
      return;
    }
    if (scenario === "resume") {
      const key = await a.evaluate(id => Object.keys(localStorage).find(k => k.endsWith(":" + id)), id);
      await a.evaluate(key => new Promise(ready => {
        navigator.locks.request(key, () => new Promise(() => ready(true)));
      }), key);
      await box(a).fill("waiting in this tab");
      let resume;
      const wait = new Promise(resolve => resume = resolve);
      await a.route("**/*.js", async route => { await wait; await route.fallback(); });
      const requested = a.waitForEvent("request", r => r.url().endsWith(".js"));
      const reload = a.reload();
      try {
        await requested;
        await box(other).fill("saved while reloading");
        await saved(other, "saved while reloading");
      } finally { resume(); }
      await reload;
      await box(a).waitFor();
      assert.equal(await box(a).inputValue(), "saved while reloading");
      await a.locator(".recovery pre").filter({ hasText: "waiting in this tab" }).waitFor();
      assert(await a.locator("main button.send").isDisabled());
      await a.getByRole("button", { name: "Dismiss local copy" }).click();
      // Keep the earlier partial recovery on screen while the user types again.
      await a.evaluate(key => sessionStorage.setItem(key, JSON.stringify({ text: "partial recovery", incomplete: true })), key);
      await a.reload();
      await a.getByText("Latest draft not saved").waitFor();
      await a.evaluate(key => {
        const set = Storage.prototype.setItem;
        Storage.prototype.setItem = function(k, v) {
          if (this === localStorage && k === key) throw new DOMException("full", "QuotaExceededError");
          set.call(this, k, v);
        };
      }, key);
      await box(a).fill("new words while full");
      await a.getByText("Draft not saved", { exact: true }).waitFor();
      for (let i = 0; i < 2; i++) {
        await a.reload();
        await box(a).waitFor();
        assert.equal(await box(a).inputValue(), "saved while reloading");
        assert.deepEqual((await a.locator(".recovery pre").allTextContents()).sort(), ["new words while full", "partial recovery"]);
        assert(await a.locator("main button.send").isDisabled());
      }
      assert.equal(posts, 0);
      console.log("Kept edits across another tab's save and a second edit during quota recovery");
      return;
    }
    if (scenario === "race" || first) {
      await Promise.all([a, other].map(p => p.locator("main button.send:enabled").waitFor()));
      const before = (await api("state")).threads.length;
      // Both keys arrive before either page can commit its clear.
      await a.evaluate(id => new Promise(resolve => {
        const key = Object.keys(localStorage).find(k => k.endsWith(":" + id));
        navigator.locks.request(key, () => new Promise(done => { window.release = done; resolve(true); }));
      }), id);
      await Promise.all([box(a).press("Enter"), box(other).press("Enter")]);
      await a.evaluate(() => window.release());
      if (first) {
        await Promise.any([a, other].map(p => p.locator("main .row.mine").filter({ hasText: "shared" }).first().waitFor()));
        await sleep(350);
        assert.equal(attempts.size, 1);
        assert.equal((await api("state")).threads.length, before + 1);
        return;
      }
      await a.locator("main .row.mine").filter({ hasText: "shared" }).first().waitFor();
      await sleep(250);
      assert.equal(attempts.size, 1, "Both pages must use the same ID for the saved revision");
      await checkHistory(["initial", "shared"]);
      await a.reload();
      await a.locator("main .row.mine").first().waitFor();
      assert.equal(await box(a).inputValue(), "");
      await box(a).fill("shared");
      await box(a).press("Enter");
      await a.locator("main .row.mine").filter({ hasText: "shared" }).nth(1).waitFor();
      await checkHistory(["initial", "shared", "shared"]);
      return;
    }
    await a.evaluate(() => window.delayNotice = true);
    await box(other).fill("other version");
    await saved(a, "other version");
    assert(await a.locator("main button.send").isEnabled());
    await box(a).press("Enter");
    await a.locator("main .composer [role=alert]").filter({ hasText: "another window" }).waitFor();
    assert.equal(posts, 0);
    if (scenario === "quota") await fillSession(a);
    await box(a).fill("local version");
    const racing = scenario === "pin-immediate";
    const big = scenario === "large-copy" || scenario === "away" || scenario === "blocked-pin" || racing;
    // Exercise the shared reference path even when a single compact
    // checkpoint would otherwise fit in an empty session.
    if (big) await a.evaluate(() => sessionStorage.setItem("other-tab-data", "x".repeat(3 * 1024 * 1024)));
    if (scenario === "blocked-pin") {
      await a.evaluate(() => {
        const set = Storage.prototype.setItem;
        Storage.prototype.setItem = function(k, v) {
          if (this === localStorage && k.includes(":picture-pin:")) throw new DOMException("full", "QuotaExceededError");
          set.call(this, k, v);
        };
      });
    }
    const bytes = big ? noisy(5) : Buffer.from(c, "base64");
    await a.locator("main .composer input[type=file]").setInputFiles({ name: "local.gif", mimeType: "image/gif", buffer: bytes });
    await a.locator("main .composer img").waitFor();
    if (big) {
      const key = await a.evaluate(id => Object.keys(sessionStorage).find(k => k.endsWith(":copy:" + id)), id);
      await a.waitForFunction(k => JSON.parse(sessionStorage[k]).images.length === 1, key);
      if (scenario === "blocked-pin") {
        await a.getByText(/could not save your latest edits/i).waitFor();
        assert(await a.locator("main button.send").isDisabled());
        assert.equal(posts, 0);
        return;
      }
      if (scenario === "away") {
        await a.reload();
        await a.locator(".recovery img").waitFor();
        await away(true);
        assert.equal(await a.locator(".recovery img").count(), 1, "Inactive original lost its picture");
        assert(await a.locator(".recovery img").evaluate((el, data) => el.src.endsWith(data), bytes.toString("base64")));
        await other.close();
        await a.getByRole("button", { name: "Dismiss local copy" }).click();
        await a.reload();
        await box(a).waitFor();
        await checkCollected(a, token, 1);
        return;
      }
      if (racing) {
        await other.close();
        await box(a).press("x");
        await a.reload();
        await a.getByRole("button", { name: "Dismiss local copy" }).click();
        await a.reload();
        await box(a).waitFor();
        await checkCollected(a, token, 1);
        return;
      }
      const verify = async () => {
        await a.locator("main .row.mine").first().waitFor();
        assert.equal(await box(a).inputValue(), "other version");
        const copy = a.locator(".composer .recovery").filter({ hasText: "local version" });
        assert.equal(await copy.count(), 1, "Local text must survive the other tab's startup");
        assert(await copy.locator("img").evaluate((img, expected) => img.src.endsWith(expected), bytes.toString("base64")));
        assert(await a.locator("main button.send").isDisabled());
        assert.equal(posts, 0);
      };
      // Force the other document to complete its cleanup before this one opens IndexedDB.
      let resume;
      const wait = new Promise(resolve => resume = resolve);
      await a.route("**/*.js", async route => { await wait; await route.fallback(); });
      const requested = a.waitForEvent("request", r => r.url().endsWith(".js"));
      const reload = a.reload();
      try {
        await requested;
        await other.reload();
        await box(other).waitFor();
      } finally { resume(); }
      await reload;
      await verify();
      await Promise.all([a.reload(), other.reload()]);
      await verify();
      console.log("5 MiB conflict survived ordered and simultaneous reloads");
      // A duplicate tab inherits a copy of sessionStorage. Dismissing its
      // inherited copy must not release the original's only reference.
      const duplicate = await context.newPage();
      const session = await a.evaluate(key => sessionStorage.getItem(key), key);
      await duplicate.addInitScript(({ key, session, id }) => {
        sessionStorage.setItem(key, session);
        localStorage.open = id;
      }, { key, session, id });
      await duplicate.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
      await duplicate.getByRole("button", { name: "Dismiss local copy" }).click();
      await duplicate.close();
      assert(await a.evaluate(() => Object.keys(localStorage).some(k => k.includes(":picture-pin:"))), "Duplicate must not unpin the original");
      const broken = await a.evaluate(() => {
        const key = Object.keys(localStorage).find(k => k.includes(":picture-pin:")).split(":picture-pin:")[0] + ":picture-pin:" + crypto.randomUUID();
        localStorage.setItem(key, "{");
        return key;
      });
      await a.reload();
      await verify();
      await a.evaluate(key => localStorage.removeItem(key), broken);
      console.log("Inherited copy and malformed foreign pin passed");
      // Disabling IndexedDB must leave the session copy recoverable.
      await a.addInitScript(() => {
        if (sessionStorage.offline) Object.defineProperty(window, "indexedDB", { value: undefined });
      });
      const missing = async () => {
        await a.reload();
        await box(a).waitFor();
        const warning = a.locator(".composer .recovery").filter({ hasText: "local version" });
        assert.match(await warning.innerText(), /image.*unavailable/i);
        assert.equal(await box(a).inputValue(), "other version");
        assert(await a.locator("main button.send").isDisabled());
        assert.equal(posts, 0);
      };
      await a.evaluate(() => sessionStorage.offline = "1");
      await missing();
      await a.evaluate(() => sessionStorage.removeItem("offline"));
      await a.reload();
      await verify();
      // This fixture owns an empty browser context and a single picture.
      const scope = require("node:crypto").createHash("sha256").update(token).digest("hex");
      await a.evaluate(scope => new Promise((resolve, reject) => {
        const open = indexedDB.open("styr-pictures:" + scope);
        open.onerror = () => reject(open.error);
        open.onsuccess = () => {
          const tx = open.result.transaction("pictures", "readwrite");
          tx.objectStore("pictures").clear();
          tx.oncomplete = () => { open.result.close(); resolve(true); };
          tx.onabort = () => reject(tx.error);
        };
      }), scope);
      await missing();
      console.log("Kept text when storage was unavailable or image was missing");
      await a.getByRole("button", { name: "Dismiss local copy" }).click();
      await a.reload();
      await box(a).waitFor();
      assert.equal(await box(a).inputValue(), "other version");
      assert.equal(await a.locator(".composer .recovery").count(), 0);
      assert.equal(await a.evaluate(() => Object.keys(localStorage).filter(k => k.includes(":picture-pin:")).length), 1);
      // The shared draft itself can also contain a reference that no longer resolves.
      await a.evaluate(id => {
        const key = Object.keys(localStorage).find(k => k.endsWith(":" + id));
        const draft = JSON.parse(localStorage[key]);
        draft.images = [{ media: "image/gif", data: { picture: crypto.randomUUID() } }];
        localStorage.setItem(key, JSON.stringify(draft));
      }, id);
      await a.reload();
      await box(a).waitFor();
      const alert = a.locator(".composer .recovery");
      assert.match(await alert.innerText(), /image.*unavailable/i);
      assert.match(await alert.innerText(), /other version/);
      assert(await a.locator("main button.send").isDisabled());
      assert.equal(posts, 0);
      return;
    }
    if (scenario === "quota") {
      await a.locator(".composer .recovery").filter({ hasText: "could not save" }).waitFor();
      assert.equal(await box(a).inputValue(), "local version");
      assert.equal(await box(other).inputValue(), "other version");
      assert.equal(posts, 0);
      return;
    }
    for (let n = 0; n < 2; n++) {
      await a.reload();
      await a.locator("main .row.mine").first().waitFor();
      assert.equal(await box(a).inputValue(), "other version");
      const copy = a.locator(".composer .recovery").filter({ hasText: "local version" });
      assert.equal(await copy.count(), 1, "Keep unsaved text alongside the saved version");
      assert.equal(await copy.locator("img").getAttribute("src"), "data:image/gif;base64," + c);
      await box(a).press("Enter");
      assert(await a.locator("main button.send").isDisabled());
      assert.equal(posts, 0);
    }
    await a.getByRole("button", { name: "Dismiss local copy" }).click();
    await a.reload();
    await a.locator("main .row.mine").first().waitFor();
    assert.equal(await a.locator(".composer .recovery").count(), 0);
    assert.equal(posts, 0);
    await box(a).press("Enter");
    await a.locator("main .row.mine").filter({ hasText: "other version" }).waitFor();
    await checkHistory(["initial", "other version"]);
  } finally { await context.close(); }
}

// The same saved revision can be visible in two processes even after a Web Lock handoff.
async function raceRevision(browser, server, cwd, delayed, runs) {
  const { origin, token, api } = server;
  const context = await browser.newContext();
  try {
    await serve(context, [origin]);
    const pages = [await context.newPage(), await context.newPage()];
    const both = fn => Promise.all(pages.map(fn));
    const box = p => p.locator("main .composer textarea");
    const posted = new Map();
    context.on("request", r => {
      if (r.method() !== "POST" || !r.url().endsWith("/send")) return;
      const id = r.url().split("/").at(-2);
      posted.get(id)?.push(r.postDataJSON().uuid);
    });
    const data = [];
    const value = "same intentional message";
    for (let i = 0; i < runs; i++) {
      const text = (delayed ? "Delayed " : "Race ") + String(i).padStart(3, "0");
      const { id } = await api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() });
      const gif = Buffer.concat([Buffer.from(i % 2 ? c : b, "base64"), Buffer.alloc(200000)]).toString("base64");
      posted.set(id, []);
      data.push({ id, text, gif });
    }
    const open = async page => {
      page.setDefaultTimeout(30000);
      await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
      await page.locator("nav button.thread").first().waitFor();
    };
    const select = async (p, text) => {
      await p.locator("nav button.thread").filter({ hasText: text }).click();
      await p.locator(".view .mine .box p").filter({ hasText: text }).waitFor();
    };
    const [a, other] = pages;
    await open(a);
    for (const { id, text, gif } of data) {
      await select(a, text);
      await box(a).fill(value);
      await a.locator("main .composer input[type=file]").setInputFiles({ name: "test.gif", mimeType: "image/gif", buffer: Buffer.from(gif, "base64") });
      await a.waitForFunction(({ id, gif }) => Object.keys(localStorage).some(k =>
        k.endsWith(":" + id) && JSON.parse(localStorage[k]).images[0]?.data === gif), { id, gif });
    }
    await open(other);
    let multiple = 0;
    for (const [i, { id, text, gif }] of data.entries()) {
      const revisions = await both(async p => {
        await select(p, text);
        await p.locator("main button.send:enabled").waitFor();
        assert.equal(await box(p).inputValue(), value);
        return p.evaluate(({ id, delayed }) => {
          const key = Object.keys(localStorage).find(k => k.endsWith(":" + id));
          const snapshot = localStorage.getItem(key);
          if (delayed) {
            // Hold only this read stale until the current window performs its own clear.
            const get = Storage.prototype.getItem, remove = Storage.prototype.removeItem;
            let cleared = false;
            Storage.prototype.getItem = function(k) {
              return !cleared && this === localStorage && k === key ? snapshot : get.call(this, k);
            };
            Storage.prototype.removeItem = function(k) {
              if (this === localStorage && k === key) cleared = true;
              return remove.call(this, k);
            };
          }
          return JSON.parse(snapshot).revision;
        }, { id, delayed });
      });
      assert(revisions[0] && revisions[0] === revisions[1]);
      // Alternate normal concurrent Enter with both requests already queued on a real Web Lock.
      if (i % 2) await a.evaluate(id => new Promise(resolve => {
        const key = Object.keys(localStorage).find(k => k.endsWith(":" + id));
        navigator.locks.request(key, () => new Promise(done => { window.release = done; resolve(true); }));
      }), id);
      await both(p => box(p).press("Enter"));
      if (i % 2) await a.evaluate(() => window.release());
      await both(p => p.locator("main .row.mine[data-key]").nth(1).waitFor());
      await sleep(120);
      const rows = async () => (await api("threads/" + id)).items.filter(i => i.kind === "user");
      const history = await rows(), batch = posted.get(id);
      if (batch.length > 1) multiple++;
      if (history.length !== 2) console.log({ delayed, i, posts: batch.length, ids: new Set(batch).size, copies: history.length - 1 });
      assert.equal(history.length, 2);
      assert(batch.length > 0 && batch.every(uuid => uuid === history[1].uuid));
      assert.equal(history[1].text, value);
      await checkPicture(server, history[1], gif);
      if (i === 0) {
        const winner = (await box(a).inputValue()) === "" ? a : other;
        await box(winner).fill(value);
        await winner.locator("main .composer input[type=file]").setInputFiles({ name: "again.gif", mimeType: "image/gif", buffer: Buffer.from(gif, "base64") });
        await winner.locator("main .composer img").waitFor();
        await box(winner).press("Enter");
        await winner.locator("main .row.mine[data-key]").nth(2).waitFor();
        const again = await rows();
        assert.equal(again.length, 3);
        assert.notEqual(again[2].uuid, history[1].uuid);
        await checkPicture(server, again[2], gif);
      }
    }
    console.log(delayed ? "Delayed snapshot" : "Simultaneous Enter", runs, "rounds,", multiple, "with multiple requests");
  } finally { await context.close(); }
}

// Closing right after Enter can keep the outbox record while the removal of its draft is lost.
async function closedAfterEnter(browser, { origin, token, api }, cwd, scenario) {
  const context = await browser.newContext();
  const errors = [], rounds = scenario === "real" ? Number(process.env.ROUNDS ?? 24) : 1;
  let collisions = 0;
  try {
    await serve(context, [origin]);
    const gif = { name: "c.gif", mimeType: "image/gif", buffer: Buffer.from(c, "base64") };
    for (let round = 0; round < rounds; round++) {
      const { id } = await api("threads", { cwd, text: "initial", images: [], uuid: crypto.randomUUID() });
      const open = async setup => {
        const page = await context.newPage();
        page.setDefaultTimeout(9000);
        page.on("pageerror", e => errors.push(e.message.split("\n")[0]));
        await page.addInitScript(id => {
          localStorage.open = id;
          const keys = Object.keys(localStorage);
          window.collided = keys.some(k => k.startsWith("thread-draft:") && k.endsWith(":" + id)) &&
            keys.some(k => k.startsWith("server-outgoing:") && JSON.parse(localStorage[k]).thread === id);
        }, id);
        if (setup) await page.addInitScript(setup, id);
        await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
        await page.locator("main .row.mine").first().waitFor();
        return page;
      };
      const box = page => page.locator("main .composer textarea");
      const mine = (page, text) => page.locator("main .row.mine").filter({ hasText: text });
      const sent = async () => (await api("threads/" + id)).items.filter(i => i.kind === "user").slice(1);
      const first = await open(scenario === "real" ? undefined : id => {
        const remove = Storage.prototype.removeItem;
        Storage.prototype.removeItem = function(k) { if (!k.endsWith(":" + id)) remove.call(this, k); };
        const fetch = window.fetch.bind(window);
        window.fetch = (...args) => String(args[0]).endsWith("/send") ? new Promise(() => {}) : fetch(...args);
      });
      await box(first).fill("shared");
      await first.locator("main .composer input[type=file]").setInputFiles(gif);
      await first.waitForFunction(id => Object.keys(localStorage).some(k => k.endsWith(":" + id) &&
        JSON.parse(localStorage[k]).text === "shared" && JSON.parse(localStorage[k]).images.length), id);
      await box(first).press("Enter");
      if (scenario === "real") await sleep(round % 2);
      else await first.waitForFunction(() => Object.keys(localStorage).some(k => k.startsWith("server-outgoing:")));
      await first.close();

      // "refused" and "edited" keep the leftover draft on the screen, as when its cleanup cannot be saved.
      const page = await open(scenario === "pending-edit" ? id => {
        if (sessionStorage.heldOnce) return;
        sessionStorage.heldOnce = "1";
        const request = LockManager.prototype.request;
        LockManager.prototype.request = function(name, ...rest) {
          if (!name.endsWith(":" + id) || window.releaseDraft) return request.call(this, name, ...rest);
          return request.call(this, name, async lock => {
            window.draftKey = name;
            await new Promise(resolve => window.releaseDraft = resolve);
            return rest[0](lock);
          });
        };
      } : scenario === "real" || scenario === "closed" ? undefined : id => {
        const request = LockManager.prototype.request;
        let refused = false;
        LockManager.prototype.request = function(name, ...rest) {
          if (refused || !name.endsWith(":" + id)) return request.call(this, name, ...rest);
          refused = true;
          return Promise.reject(new Error("refused"));
        };
      });
      const collided = await page.evaluate(() => window.collided);
      if (collided) collisions++;
      if (scenario !== "real") assert(collided, "Both records must survive the close");
      if (scenario === "refused" || scenario === "edited") assert.equal(await box(page).inputValue(), "shared");
      await sleep(50);
      if (scenario === "pending-edit") {
        await page.waitForFunction(() => !!window.releaseDraft);
        await box(page).fill("shared\n");
        await page.evaluate(() => {
          window.releaseDraft();
          return navigator.locks.request(window.draftKey, () => {});
        });
        assert.equal(await box(page).inputValue(), "shared\n");
        await page.reload();
        await box(page).waitFor();
        assert.equal(await box(page).inputValue(), "shared\n");
        assert.equal((await sent()).length, 0);
        await page.close();
        continue;
      }
      if (scenario === "edited") await box(page).fill("newer edit");
      // What the user would do: the draft is back, so send it.
      const offered = await box(page).inputValue();
      if (offered) await box(page).press("Enter");
      if (scenario === "closed") assert.equal(offered, "", "The outbox already has this message");
      const retry = page.getByRole("button", { name: "Try again", exact: true });
      if (scenario === "closed" || scenario === "edited") await retry.click();
      else if (scenario === "real" && !offered && await retry.count()) await retry.click({ timeout: 1000 }).catch(() => {});
      const expected = scenario === "edited" ? ["newer edit", "shared"] : ["shared"];
      for (let i = 0; i < 80 && (await sent()).length < expected.length; i++) await sleep(25);
      await page.waitForFunction(() => !Object.keys(localStorage).some(k => k.startsWith("server-outgoing:")));
      const rows = await sent();
      assert.deepEqual(rows.map(i => i.text).sort(), expected);
      for (const row of rows) await checkPicture({ origin, token }, row, c);
      assert.equal(await mine(page, "shared").count(), 1);
      assert.equal(await box(page).inputValue(), "");
      if (scenario !== "real") {
        await box(page).fill("Send still works");
        await page.locator("main button.send:enabled").click();
        await mine(page, "Send still works").waitFor();
        for (let i = 0; i < 80 && (await sent()).length <= expected.length; i++) await sleep(25);
        assert.equal((await sent()).length, expected.length + 1);
      }
      assert.deepEqual(errors, []);
      await page.close();
    }
    console.log("closed after Enter:", scenario, rounds, "rounds,", collisions, "with both records");
  } catch (error) {
    // Only Svelte's own code, never page content.
    console.error("closed after Enter:", scenario, "page errors", errors.map(e => /[a-z]+(_[a-z]+)+/.exec(e)?.[0] ?? "other"));
    throw error;
  } finally { await context.close(); }
}

// Both tabs load a large first draft before either can start a thread or edit it.
async function competingFirst(browser, server, cwd, edit) {
  const { origin, token, api } = server;
  const context = await browser.newContext();
  try {
    await serve(context, [origin]);
    const pages = [await context.newPage(), await context.newPage()];
    const both = fn => Promise.all(pages.map(fn));
    const box = p => p.locator("main .composer textarea");
    const posts = [];
    context.on("request", r => {
      if (r.method() === "POST" && r.url().endsWith("/api/threads")) posts.push(r.postDataJSON().uuid);
    });
    const [a, other] = pages;
    const before = (await api("state")).threads.length;
    const gif = Buffer.concat([Buffer.from(b, "base64"), Buffer.alloc(1000000)]).toString("base64");
    for (const p of pages) {
      p.setDefaultTimeout(30000);
      await p.addInitScript(cwd => localStorage.folder = cwd, cwd);
      await p.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
      await p.locator("nav button.new").click();
      if (p === a) {
        await box(a).fill("first message");
        await a.locator("main .composer input[type=file]").setInputFiles({ name: "big.gif", mimeType: "image/gif", buffer: Buffer.from(gif, "base64") });
        await a.waitForFunction(() => Object.keys(localStorage).some(k => k.endsWith(":new") && JSON.parse(localStorage[k]).images.length === 1));
      }
      await p.locator("main .composer img").waitFor();
      await p.locator("main button.send:enabled").waitFor();
    }
    const rev = await both(p => p.evaluate(() => JSON.parse(localStorage[Object.keys(localStorage).find(k => k.endsWith(":new"))]).revision));
    assert(rev[0] && rev[0] === rev[1]);
    if (edit) {
      await both((p, i) => box(p).fill("edit " + i));
      await sleep(500);
      await both(async p => { await p.reload(); await p.locator("main .composer img").first().waitFor(); });
      const versions = await both(async p => [await box(p).inputValue(), ...await p.locator(".composer .recovery pre").allTextContents()]);
      assert.deepEqual([...new Set(versions.flat())].sort(), ["edit 0", "edit 1"]);
      const copies = await both(p => p.locator(".composer .recovery img").count());
      assert.equal(copies[0] + copies[1], 1);
      assert.equal(posts.length, 0);
      console.log("Both edits and attachments recovered");
      return;
    }
    await both(p => box(p).press("Enter"));
    await Promise.any([a, other].map(p => p.locator("main .row.mine").first().waitFor()));
    await sleep(600);
    const threads = (await api("state")).threads;
    console.log("First with 1 MB", { posts: posts.length, ids: new Set(posts).size, created: threads.length - before });
    assert.equal(new Set(posts).size, 1);
    assert.equal(threads.length, before + 1);
    const match = [];
    for (const t of threads) {
      const { items } = await api("threads/" + t.id);
      match.push(...items.filter(i => i.kind === "user" && i.uuid === posts[0]));
    }
    assert.equal(match.length, 1);
    assert.equal(match[0].text, "first message");
    await checkPicture(server, match[0], gif);
  } finally { await context.close(); }
}

async function interruptedFirst(browser, { origin, token, api }, cwd) {
  const context = await browser.newContext();
  try {
    await serve(context, [origin]);
    const { id } = await api("threads", { cwd, text: "saved thread", uuid: crypto.randomUUID(), images: [] });
    const box = p => p.locator("main .composer textarea");
    async function open() {
      const p = await context.newPage();
      p.setDefaultTimeout(20000);
      await p.addInitScript(cwd => localStorage.folder = cwd, cwd);
      await p.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
      await p.locator("nav button.new").click();
      return p;
    }
    const a = await open();
    const thread = a.locator("nav button.thread").filter({ hasText: "saved thread" });
    await thread.click();
    await box(a).fill("preserve this");
    await a.waitForFunction(id => Object.keys(localStorage).some(k => k.endsWith(":" + id) && JSON.parse(localStorage[k]).text === "preserve this"), id);
    await a.evaluate(() => {
      const write = Storage.prototype.setItem;
      const remove = Storage.prototype.removeItem;
      Storage.prototype.setItem = function(k, v) {
        if (k.startsWith("server-outgoing:")) throw new DOMException("full", "QuotaExceededError");
        return write.call(this, k, v);
      };
      Storage.prototype.removeItem = function(k) {
        if (k.startsWith("thread-draft:")) window.removed = true;
        return remove.call(this, k);
      };
    });
    await box(a).press("Enter");
    await a.locator("nav .toast").waitFor();
    assert.equal(await a.evaluate(() => !!window.removed), false, "Never clear before the outbox is saved");
    assert.equal(await box(a).inputValue(), "preserve this");
    assert.equal((await api("threads/" + id)).items.filter(i => i.kind === "user").length, 1);
    await a.locator("nav button.new").click();
    await box(a).fill("pending");
    let held;
    const pending = new Promise(resolve => held = resolve);
    await a.route("**/api/threads", route => held(route));
    await a.locator("main button.send:enabled").click();
    const route = await pending;
    const other = await open();
    assert.equal(await box(other).inputValue(), "pending");
    await box(other).fill("replacement");
    await other.waitForFunction(() => Object.keys(localStorage).some(k => k.endsWith(":new") && JSON.parse(localStorage[k]).text === "replacement"));
    await a.reload();
    await route.abort().catch(() => {});
    await a.locator("nav button.new").click();
    assert.equal(await box(a).inputValue(), "replacement");
    assert.equal(await a.locator(".composer .recovery pre").textContent(), "pending");
    await a.getByRole("button", { name: "Dismiss local copy" }).click();
    await fillSession(a);
    await box(other).fill("newer");
    await a.locator(".composer [role=alert]").waitFor();
    await box(a).fill("unsaved");
    const warning = a.locator(".composer .recovery").filter({ hasText: "could not save" });
    await warning.waitFor();
    await thread.click();
    await a.locator("nav button.new").click();
    assert.equal(await box(a).inputValue(), "unsaved");
    assert.equal(await warning.count(), 1, "The full-storage warning must survive a thread switch");
  } finally { await context.close(); }
}

async function largeFollowups(browser, server, cwd) {
  const { api, token, origin } = server;
  const context = await browser.newContext();
  try {
    await serve(context, [origin]);
    const create = text => api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() });
    const first = await create("Large first");
    const second = await create("Large second");
    const page = await context.newPage();
    page.setDefaultTimeout(10000);
    await page.addInitScript(id => localStorage.open = id, first.id);
    await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
    const box = page.locator("main .composer textarea");
    const picture = page.locator("main .composer img");
    const pick = page.locator("main .composer input[type=file]");
    async function attach(size, fill) {
      const buffer = Buffer.concat([Buffer.from(b, "base64"), Buffer.alloc(Math.floor(size * 1024 * 1024), fill)]);
      await box.fill("Attachment " + fill);
      await pick.setInputFiles({ name: "large.gif", mimeType: "image/gif", buffer });
      await picture.waitFor();
      return buffer.toString("base64");
    }
    const select = title => page.locator("button.thread").filter({ hasText: title }).click();
    let falseFailure = false;
    await page.route("**/api/images/*", async route => {
      await sleep(2000);
      await route.continue().catch(() => {});
    });
    async function send(id, data, fill) {
      assert.equal(await box.inputValue(), "Attachment " + fill);
      assert(await picture.evaluate((img, expected) => img.src.endsWith(expected), data));
      const posted = page.waitForResponse(r => r.url().endsWith("/send") && r.request().method() === "POST");
      await page.locator("main button.send").click();
      assert.equal((await posted).status(), 200);
      const rows = (await api("threads/" + id)).items.filter(i => i.text === "Attachment " + fill);
      assert.equal(rows.length, 1);
      await checkPicture(server, rows[0], data);
      await page.waitForFunction(() => !Object.keys(localStorage).some(k => k.startsWith("server-outgoing:")));
      falseFailure ||= await page.evaluate(() => window.failed);
      console.log("exact image", fill);
    }
    await box.waitFor();
    await page.evaluate(() => {
      window.failed = false;
      new MutationObserver(() => {
        if (document.querySelector(".row.mine .bad")) window.failed = true;
      }).observe(document.body, { childList: true, subtree: true });
    });
    await send(first.id, await attach(2, 1), 1);
    const a = await attach(1.5, 2);
    await select("Large second");
    const d = await attach(1.5, 3);
    await select("Large first");
    await send(first.id, a, 2);
    await select("Large second");
    await send(second.id, d, 3);
    await select("Large first");
    // The edit must survive even if pagehide interrupts a queued draft write.
    await page.evaluate(async ({ id, token }) => {
      const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
      const scope = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
      await new Promise(resolve => {
        navigator.locks.request("thread-draft:" + scope + ":" + id, () => new Promise(() => resolve(true)));
      });
    }, { id: first.id, token });
    const big = await attach(4.9, 4);
    await page.reload();
    await picture.waitFor();
    await send(first.id, big, 4);
    assert(!falseFailure, "Delayed image checks must not mark the message as failed");
    // Crash-safe handoff: a failed request must retain one shared picture on reload.
    await page.route("**/send", route => route.abort());
    const kept = await attach(4.9, 5);
    await page.locator("main button.send").click();
    await page.locator("main .row.mine .bad").waitFor();
    await page.reload();
    await page.locator("main .row.mine .bad").waitFor();
    const row = page.locator("main .row.mine").filter({ hasText: "Attachment 5" });
    assert(await row.locator("button img").evaluate((img, expected) => img.src.endsWith(expected), kept));
    assert(!(await api("threads/" + first.id)).items.some(i => i.text === "Attachment 5"));
    await row.getByRole("button", { name: "Remove", exact: true }).click();
    await page.reload();
    await box.waitFor();
    await checkCollected(page, token);
    await page.addInitScript(() => Object.defineProperty(window, "indexedDB", { value: undefined }));
    await page.reload();
    await box.waitFor();
    await attach(4.9, 6);
    await page.locator("main .composer [role=alert]").filter({ hasText: "Keep this window open" }).waitFor();
    assert.equal(await box.inputValue(), "Attachment 6");
    console.log("Unconfirmed attachment restored, orphan cleanup and storage warning passed");
  } finally { await context.close(); }
}

// A queued original loses its read confirmation at restart. Only a confirmed retry may replace it.
async function replacementReceipt(browser, home, cwd) {
  const uuid = crypto.randomUUID();
  const text = "egen tur";
  const images = [{ media: "image/gif", data: b }];
  let id;
  await withServer(home, async ({ api }) => {
    await api("trust", { cwd });
    id = (await api("threads", { cwd, uuid, text, images })).id;
    for (let n = 0; n < 100; n++) {
      if ((await api("threads/" + id)).items.some(i => i.uuid === uuid && i.status === "queued")) return;
      await sleep(50);
    }
    assert.fail("Message never queued");
  });
  fs.rmSync(path.join(home, "port"), { force: true });
  const thread = "threads/" + id;
  await withServer(home, async ({ api }) => {
    const original = (await api(thread)).items.find(i => i.uuid === uuid);
    assert.equal(original.status, "uncertain");
    await api(thread + "/again", { uuid, confirm_uncertain: true });
  });
  fs.rmSync(path.join(home, "port"), { force: true });
  await withServer(home, async server => {
    const { api, origin, token } = server;
    const receipt = await api(thread + "/withdraw?uuid=" + uuid);
    const users = (await api(thread)).items.filter(i => i.kind === "user");
    assert.equal(users.length, 1);
    assert.notEqual(users[0].uuid, uuid);
    assert.deepEqual(receipt, { withdrawn: false, replacement: users[0].uuid });
    await checkPicture(server, users[0], b);
    const scope = require("node:crypto").createHash("sha256").update(token).digest("hex");
    const key = "server-outgoing:" + scope + ":" + uuid;
    for (const data of [b, c]) {
      const context = await browser.newContext();
      try {
        await serve(context, [origin]);
        const page = await context.newPage();
        let posts = 0;
        page.on("request", r => { if (/\/(send|again)$/.test(r.url()) && r.method() === "POST") posts++; });
        const message = { text, uuid, images: [{ media: "image/gif", data }] };
        await page.addInitScript(({ key, id, message }) => {
          localStorage.open = id;
          localStorage.setItem(key, JSON.stringify({ thread: id, message }));
        }, { key, id, message });
        await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
        if (data === b) {
          await page.waitForFunction(key => localStorage.getItem(key) === null, key);
          assert.equal(await page.locator(".row.mine .bad").count(), 0);
        } else {
          await page.locator(".row.mine .bad").filter({ hasText: "could not be confirmed" }).waitFor();
          assert.deepEqual(await page.evaluate(key => JSON.parse(localStorage[key]).message, key), message);
        }
        assert.equal(posts, 0);
      } finally { await context.close(); }
    }
  });
}

// Force a saved revision collision. Ordinary take-back generates a fresh revision.
async function reusedWithdrawal(browser, home, cwd, otherThread) {
  const context = await browser.newContext();
  const uuid = crypto.randomUUID();
  const text = "Keep this message and picture";
  const images = [{ media: "image/gif", data: c }];
  let id;
  let posts = 0;
  context.on("request", r => {
    if (r.method() === "POST" && r.url().endsWith("/send")) posts++;
  });
  async function check(page, api) {
    await page.locator("main .row.mine .bad").waitFor();
    const row = page.locator("main .row.mine").filter({ hasText: text });
    assert.equal(await row.count(), 1);
    assert.equal(await row.locator("button img").getAttribute("src"), "data:image/gif;base64," + c);
    assert.equal(await page.locator("main .composer textarea").inputValue(), "");
    const saved = await page.evaluate(uuid => {
      const key = Object.keys(localStorage).find(k => k.startsWith("server-outgoing:") && k.endsWith(":" + uuid));
      return key && JSON.parse(localStorage[key]);
    }, uuid);
    assert.equal(saved.thread, id);
    assert.equal(saved.message.text, text);
    assert.deepEqual(saved.message.images, images);
    assert(!(await api("threads/" + id)).items.some(i => i.uuid === uuid || i.text === text));
    assert.equal(posts, 1);
  }
  async function open({ origin, token }) {
    await serve(context, [origin]);
    const page = await context.newPage();
    page.setDefaultTimeout(9000);
    await page.addInitScript(id => localStorage.open = id, id);
    await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
    await page.locator("main .composer textarea").waitFor();
    return page;
  }
  try {
    await withServer(home, async ({ api }) => {
      await api("trust", { cwd });
      const create = text => api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() });
      const original = await create("långsamt original");
      const thread = "threads/" + original.id;
      await api(thread + "/send", { uuid, text: "Taken back", images: [{ media: "image/gif", data: b }] });
      await api(thread + "/withdraw", { uuid });
      assert(!(await api(thread)).items.some(i => i.uuid === uuid));
      id = otherThread ? (await create("Another thread")).id : original.id;
    });
    fs.rmSync(path.join(home, "port"), { force: true });
    await withServer(home, async server => {
      const page = await open(server);
      const scope = require("node:crypto").createHash("sha256").update(server.token).digest("hex");
      await page.evaluate(({ key, draft }) => localStorage.setItem(key, JSON.stringify(draft)), {
        key: "thread-draft:" + scope + ":" + id, draft: { text, images, pending: [], revision: uuid }
      });
      await page.reload();
      await page.locator("main .composer img").waitFor();
      const response = page.waitForResponse(r => r.url().endsWith("/send") && r.request().method() === "POST");
      await page.locator("main button.send").click();
      const receipt = await response;
      assert.deepEqual(receipt.request().postDataJSON(), { uuid, text, images });
      console.log("withdrawn ID", otherThread ? "other thread" : "same thread", receipt.status());
      assert.equal(receipt.status(), otherThread || mode === "--replacement" ? 400 : 200);
      await check(page, server.api);
      await page.reload();
      await check(page, server.api);
      await page.close();
    });
    fs.rmSync(path.join(home, "port"), { force: true });
    await withServer(home, async server => {
      const page = await open(server);
      await check(page, server.api);
      await page.close();
    });
  } finally { await context.close(); }
}

async function withServer(home, use) {
  const child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true,
    env: { ...process.env, STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: mode === "--revision" ? "1" : "25" } });
  const exited = new Promise(resolve => child.once("exit", resolve));
  let api;
  try {
    for (let i = 0; i < 300 && !fs.existsSync(path.join(home, "port")); i++) await sleep(100);
    const read = file => fs.readFileSync(path.join(home, file), "utf8").trim();
    const origin = "http://127.0.0.1:" + read("port"), token = read("token");
    api = async (url, data) => {
      const r = await fetch(origin + "/api/" + url, { method: data ? "POST" : "GET",
        headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
      assert.equal(r.status, 200);
      return r.json();
    };
    await use({ origin, token, api });
  } finally {
    if (api) await api("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(3000, "timeout")]) === "timeout") child.kill();
    await exited;
  }
}

async function runEngine(name, engine) {
  const home = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "hub-styr-withdraw-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
  const windowServer = require("node:http").createServer((req, res) => {
    res.writeHead(200, { "Content-Type": "text/html" });
    res.end(fs.readFileSync("app/dist/index.html"));
  });
  await new Promise(resolve => windowServer.listen(0, "127.0.0.1", resolve));
  windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
  try {
    if (mode === "--withdrawn-id" || mode === "--replacement") {
      const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
      try {
        if (mode === "--replacement") {
          await replacementReceipt(browser, home, cwd);
          console.log(name, "verified replacement and rejected wrong image");
        }
        for (const other of [false, true]) {
          const data = path.join(home, other ? "other" : "same");
          fs.mkdirSync(data);
          await reusedWithdrawal(browser, data, cwd, other);
        }
        console.log(name, "withdrawn ID recovery");
      } finally { await browser.close(); }
      return;
    }
    await withServer(home, async server => {
      const { api, origin, token } = server;
      await api("trust", { cwd });
      if (mode === "--outbox") return compareServers(home, server, cwd);
      const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
      try {
        if (mode === "--tab-pictures") {
          await competingDrafts(browser, server, cwd, "resume");
          for (const scenario of ["resaved", "full-3", "full-5", "away", "blocked-pin", "pin-immediate"]) {
            console.log(name, scenario);
            await competingDrafts(browser, server, cwd, scenario);
          }
          await competingDrafts(browser, server, cwd, "large-copy");
          console.log(name, "tab picture recovery passed");
          return;
        }
        if (mode === "--large") return await largeFollowups(browser, server, cwd);
        if (mode === "--revision") {
          console.log("Loopback ports", new URL(origin).port, new URL(windowOrigin).port);
          await interruptedFirst(browser, server, cwd);
          await competingFirst(browser, server, cwd, false);
          await competingFirst(browser, server, cwd, true);
          await raceRevision(browser, server, cwd, false, Number(process.env.ROUNDS ?? 10));
          await raceRevision(browser, server, cwd, true, 2);
          return;
        }
        if (mode === "--close") {
          for (const scenario of ["pending-edit", "closed", "refused", "edited", "real"]) {
            try {
              await closedAfterEnter(browser, server, cwd, scenario);
              console.log(name, scenario, "passed");
            } catch (error) {
              console.error(name, scenario, error.name, error.stack.split("\n").filter(s => s.includes("withdraw-recovery.test.cjs:")).join("\n"));
              process.exitCode = 1;
            }
          }
          return;
        }
        if (mode === "--drafts") {
          for (const scenario of ["race", "conflict", "quota", "first", "receipt"]) {
            try {
              await competingDrafts(browser, server, cwd, scenario);
              console.log(name, scenario, "passed");
            } catch (error) {
              console.error(name, scenario, error.name, error.stack.split("\n").filter(s => s.includes("withdraw-recovery.test.cjs:")).join("\n"));
              process.exitCode = 1;
            }
          }
          return;
        }
        if (mode === "--first") {
          for (const [what, how] of Object.entries({
            live: { concurrent: "live" }, concurrent: { restart: true, concurrent: true }, reload: {}, withdrawn: { withdraw: true },
            restart: { restart: true }, edited: { change: "edited message" }, "edited after restart": { restart: true, change: "edited message" },
            resent: { restart: true, withdraw: true, resent: true },
            replaced: { restart: true, withdraw: true, replaced: true },
          })) {
            const own = path.join(home, what.replaceAll(" ", "-"));
            fs.mkdirSync(own);
            await firstMessage(browser, own, cwd, how);
            console.log(name, "first message with a lost answer:", what);
          }
          return;
        }
        if (mode === "--response") {
          console.log("Loopback ports", new URL(origin).port, new URL(windowOrigin).port);
          return await require("./response.cjs")(browser, server, cwd, windowOrigin, serve);
        }
        if (mode === "--decisions") {
          await decisions(browser, server, cwd);
          console.log(name, "two decisions with one agent request ID");
          await decisions(browser, server, cwd, true);
          console.log(name, "reconnect and 503 before and after decision delivery");
          await replayedResult(browser, server, cwd);
          console.log(name, "replayed success leaves the second outcome unknown and both choices visible");
          return;
        }
        if (mode === "--narrow") {
          const { id } = await api("threads", { cwd, text: "lov", images: [], uuid: crypto.randomUUID() });
          const page = await browser.newPage({ hasTouch: true });
          page.setDefaultTimeout(5000);
          await serve(page.context(), [origin]);
          await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
          await require("./narrow-window.test.cjs")(page, api, id, cwd);
          console.log(name, "narrow permissions passed");
          return;
        }
        assert.equal(mode, "", "Missing probe implementation");
        for (const scenario of ["crowded", "crowded-private", "exhausted", "replace", "full", "stale", "reload", "lost", "success", "switch", "older", "refused", "quota"]) {
          console.log(name, scenario);
          await probe(browser, scenario, origin, token, api, cwd);
        }
        console.log(name, "crowded-staged");
        await probe(browser, "crowded-staged", origin, token, api, cwd);
      } finally { await browser.close(); }
    });
  } finally {
    windowServer.close();
    fs.rmSync(home, { recursive: true, force: true });
  }
}
// Do not carry outstanding fake turns or browser state between engines.
async function run() {
  console.log("Recovery probe", mode || "default", engines.join(", "));
  if (mode === "--outbox") return runEngine();
  for (const name of engines) await runEngine(name, browsers[name]);
}

run().catch(error => {
  // A browser error can contain the bootstrap URL. Report the failing line only.
  console.error(error.name, error.stack.split("\n").filter(s => s.includes("withdraw-recovery.test.cjs:")).join("\n"));
  process.exitCode = 1;
});
