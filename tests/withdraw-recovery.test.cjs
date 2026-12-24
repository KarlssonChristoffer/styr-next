// Run against a private loopback styrd and fake_claude. Never use an existing server or project.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

let windowOrigin;
const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const b = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
const c = "R0lGODlhAQABAIAAAAD/AP///ywAAAAAAQABAAACAUwAOw==";

async function fillSession(page) {
  await page.evaluate(() => {
    for (let size = 1024 * 1024; size > 0; size = Math.floor(size / 2)) {
      try {
        while (true) sessionStorage.setItem("fill-" + sessionStorage.length, "x".repeat(size));
      } catch (e) {
        if (e.name !== "QuotaExceededError") throw e;
      }
    }
  });
}

async function reloadWhileSaving(page, scenario, id, read) {
  const box = page.locator("main .composer textarea");
  const picker = page.locator("main .composer input[type=file]");
  const picture = page.locator("main .composer img");
  const large = data => ({ name: "large.gif", mimeType: "image/gif", buffer: Buffer.concat([Buffer.from(data, "base64"), Buffer.alloc(2 * 1024 * 1024)]) });
  await box.fill("previous");
  if (scenario === "replace") await picker.setInputFiles(large(b));
  await page.waitForFunction(({ id, count }) => Object.keys(localStorage).some(k => {
    if (!k.endsWith(":" + id)) return false;
    const draft = JSON.parse(localStorage[k]);
    return draft.text === "previous" && draft.images.length === count;
  }), { id, count: Number(scenario === "replace") });
  await page.evaluate(id => new Promise(resolve => {
    const key = Object.keys(localStorage).find(k => k.endsWith(":" + id));
    navigator.locks.request(key, () => new Promise(() => resolve(true)));
  }), id);
  if (scenario === "crowded" || scenario === "exhausted") {
    const foreign = "thread-draft:" + "f".repeat(64) + ":" + id;
    const saved = JSON.stringify({ revision: null, text: "Other server", images: [{ media: "image/gif", data: large(b).buffer.toString("base64") }] });
    await page.evaluate(({ foreign, saved }) => sessionStorage.setItem(foreign, saved), { foreign, saved });
    if (scenario === "exhausted") await fillSession(page);
    await box.fill("Latest edit");
    await picker.setInputFiles(large(c));
    await picture.waitFor();
    const warning = page.locator("main .composer [role=alert]");
    for (let i = 0; i < 2; i++) {
      await page.reload();
      await box.waitFor();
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
  await context.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.protocol === "blob:") return route.continue();
    if (url.origin === origin && url.pathname.startsWith("/api/")) return route.continue();
    if (url.origin !== windowOrigin) return route.abort();
    if (url.pathname === "/") return route.continue();
    const file = path.join("app/dist", url.pathname);
    if (!fs.existsSync(file)) return route.abort();
    return route.fulfill({ path: file });
  });
  await page.addInitScript(({ id, scenario }) => {
    localStorage.open = id;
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
  if (["replace", "full", "crowded", "exhausted"].includes(scenario)) {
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
      await stale.locator("nav .toast").filter({ hasText: "Draft not saved" }).waitFor({ timeout: 5000 });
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
  const child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true,
    env: { ...process.env, STYR_HOME: home, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "25" } });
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
    await api("trust", { cwd });
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      for (const scenario of ["crowded", "exhausted", "replace", "full", "stale", "reload", "lost", "success", "switch", "older", "refused", "quota"]) {
        console.log(name, scenario);
        await probe(browser, scenario, origin, token, api, cwd);
      }
    } finally { await browser.close(); }
  } finally {
    windowServer.close();
    if (api) await api("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(3000, "timeout")]) === "timeout") child.kill();
    await exited;
    fs.rmSync(home, { recursive: true, force: true });
  }
}
// Do not carry outstanding fake turns or browser state between engines.
async function run() {
  for (const [name, engine] of Object.entries({ chrome: chromium, webkit, firefox })) await runEngine(name, engine);
}

run().catch(error => {
  // A browser error can contain the bootstrap URL. Report the failing line only.
  console.error(error.name, error.stack.split("\n").filter(s => s.includes("withdraw-recovery.test.cjs:")).join("\n"));
  process.exitCode = 1;
});
