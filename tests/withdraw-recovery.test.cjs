// Run against a private loopback styrd and fake_claude. Never use an existing server or project.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const windowOrigin = "http://127.0.0.1:1430";
const bin = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));
const b = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==";
const c = "R0lGODlhAQABAIAAAAD/AP///ywAAAAAAQABAAACAUwAOw==";

async function probe(browser, scenario, origin, token, api, cwd) {
  const page = await browser.newPage();
  page.setDefaultTimeout(6000);
  const post = (url, text, images = []) => api(url, { cwd, text, images, uuid: crypto.randomUUID() });
  const { id } = await post("threads", "långsamt " + scenario);
  const thread = "threads/" + id;
  await post(thread + "/send", "B", [{ media: "image/gif", data: b }]);
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin === origin && url.pathname.startsWith("/api/")) return route.continue();
    if (url.origin !== windowOrigin) return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.addInitScript(({ id, scenario }) => {
    localStorage.open = id;
    const fetch = window.fetch.bind(window);
    window.fetch = async (...args) => {
      if (!String(args[0]).endsWith("/withdraw")) return fetch(...args);
      window.attempts = (window.attempts || 0) + 1;
      if (scenario === "refused") return new Response("{}", { status: 400 });
      const response = await fetch(...args);
      window.committed = response.ok;
      if (scenario === "lost") throw Error("lost receipt");
      if (scenario === "reload" || scenario === "switch") await new Promise(resolve => window.release = resolve);
      return response;
    };
  }, { id, scenario });
  await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
  const box = page.locator("main .composer textarea");
  const pictures = page.locator("main .composer img");
  const take = page.getByRole("button", { name: "Ta tillbaka", exact: true });
  await take.waitFor();
  await box.fill("C");
  await page.locator("main .composer input[type=file]").setInputFiles({ name: "c.gif", mimeType: "image/gif", buffer: Buffer.from(c, "base64") });
  await pictures.first().waitFor();
  if (scenario === "quota") await page.evaluate(() => {
    Storage.prototype.setItem = () => { throw new DOMException("full", "QuotaExceededError"); };
  });
  await take.click();
  const rejected = ["refused", "quota"].includes(scenario);
  if (rejected) {
    await page.locator("nav .toast").waitFor();
    assert.equal(await page.evaluate(() => window.attempts || 0), scenario === "quota" ? 0 : 1);
  } else {
    await page.waitForFunction(() => window.committed);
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
    if (i || scenario === "reload") await page.reload();
    console.log("checking draft", i, "server user count", (await api(thread)).items.filter(x=>x.kind==="user").length);
    await page.waitForFunction(text => document.querySelector("main .composer textarea")?.value === text, expected);
    assert.deepEqual(await pictures.evaluateAll(all => all.map(img => img.src.split(",")[1])), rejected ? [c] : [b, c]);
    const users = (await api(thread)).items.filter(i => i.kind === "user");
    assert.equal(users.length, rejected ? 2 : 1);
    assert.equal(users.filter(i => i.text === "B").length, Number(rejected));
  }
  await page.close();
}

async function run() {
  const home = fs.mkdtempSync(path.join(require("node:os").tmpdir(), "hub-styr-withdraw-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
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
    for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
      const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
      try {
        for (const scenario of ["reload", "lost", "success", "switch", "refused", "quota"]) {
          console.log(name, scenario);
          await probe(browser, scenario, origin, token, api, cwd);
        }
      } finally { await browser.close(); }
    }
  } finally {
    if (api) await api("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(3000, "timeout")]) === "timeout") child.kill();
    await exited;
    fs.rmSync(home, { recursive: true, force: true });
  }
}
run().catch(error => {
  // A browser error can contain the bootstrap URL. Report the failing line only.
  console.error(error.name, error.stack.split("\n").filter(s => s.includes("withdraw-recovery.test.cjs:")).join("\n"));
  process.exitCode = 1;
});
