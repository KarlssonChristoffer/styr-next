// Exercise the built window with delayed withdrawals and competing notices, without opening a port.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const warning = "A message is waiting. Take it back or wait until the agent has read it.";

async function probe(page, name) {
  page.setDefaultTimeout(4000);
  const threads = ["Alfa", "Beta"].map(id => ({
    id, title: id, cwd: "/tmp/example", state: "idle", created: 1, updated: 1,
  }));
  const message = { kind: "user", uuid: "b", id: 1, text: "B", images: [], ts: 1, status: "queued" };
  let release, blocked, failure, second;
  await page.routeWebSocket("**/ws", ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))));
  await page.route("**/*", async route => {
    const req = route.request(), url = new URL(req.url()), p = url.pathname;
    if (url.origin !== "http://127.0.0.1:1430") return route.abort();
    if (p === "/api/state") return route.fulfill({ json: { threads, folders: [], claude: true } });
    if (req.method() === "PATCH") return route.fulfill({ status: 400, json: { error: failure } });
    if (p.endsWith("/withdraw") && req.method() === "GET") return route.fulfill({ json: { withdrawn: false } });
    if (p.endsWith("/withdraw")) {
      await blocked;
      return route.fulfill({ json: {} });
    }
    if (p.endsWith("/Alfa") || p.endsWith("/Beta")) {
      const items = second ? [message, { ...message, uuid: "c", id: 2, text: "C" }] : [message];
      return route.fulfill({ json: { rev: 1, items } });
    }
    if (p.startsWith("/api/")) return route.fulfill({ json: {} });
    return route.fulfill({ path: path.join("app/dist", p === "/" ? "index.html" : p) });
  });

  const open = id => page.locator("nav .thread").filter({ hasText: id }).click();
  const toast = page.locator("nav .toast");
  async function refuse(text) {
    failure = text === warning && !second ? "Ett meddelande väntar. Ta tillbaka det eller vänta tills agenten har läst det." : text;
    await page.getByRole("button", { name: "Archive", exact: true }).click();
    await toast.filter({ hasText: text }).waitFor();
  }
  for (const scenario of ["last", "another pending", "both", "other thread", "new error"]) {
    second = scenario === "another pending" || scenario === "both";
    blocked = new Promise(resolve => release = resolve);
    await page.goto("about:blank");
    await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
    await open(scenario === "other thread" ? "Beta" : "Alfa");
    await refuse(warning);
    if (scenario === "other thread") await open("Alfa");
    const action = page.locator("main .row.mine").first().getByRole("button", { name: "Take back", exact: true });
    await action.waitFor();
    const requested = page.waitForRequest("**/Alfa/withdraw");
    await action.click();
    await requested;
    if (scenario === "both") {
      const next = page.waitForRequest("**/Alfa/withdraw");
      await page.getByRole("button", { name: "Take back", exact: true }).last().click();
      assert.equal((await next).postDataJSON().uuid, "c");
    }
    if (scenario === "new error") await refuse("Annat fel");
    release();
    await page.waitForFunction(both => {
      const draft = document.querySelector("main .composer textarea")?.value;
      return both ? ["C\nB", "B\nC"].includes(draft) : draft === "B";
    }, scenario === "both");
    if (scenario === "last" || scenario === "both") assert.equal(await toast.count(), 0, "Stale archive warning");
    else assert.equal(await toast.innerText(), scenario === "new error" ? failure : warning);
    await page.evaluate(() => localStorage.clear());
  }
  message.status = "uncertain";
  second = false;
  await page.goto("about:blank");
  await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
  await open("Alfa");
  await page.getByText(/Delivery uncertain/).waitFor();
  assert.equal(await page.getByText("Send now", { exact: true }).count(), 0);
  const retries = [];
  page.on("request", r => { if (r.url().endsWith("/again")) retries.push(r.postDataJSON()); });
  const review = page.getByRole("button", { name: "Review retry" });
  await review.click();
  await page.getByRole("button", { name: "Cancel retry" }).click();
  await review.click();
  assert.deepEqual(retries, []);
  const sent = page.waitForRequest("**/Alfa/again");
  await page.getByRole("button", { name: "Send again anyway" }).click();
  await sent;
  assert.deepEqual(retries, [{ uuid: "b", confirm_uncertain: true }]);
  message.status = "queued";
  // Delay only the shared write. The browser releases its real lock on reload.
  await page.goto("about:blank");
  await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
  await open("Alfa");
  const box = page.locator("main textarea");
  await box.fill("before");
  await page.waitForFunction(() => Object.keys(localStorage).some(k => k.endsWith(":Alfa") && localStorage[k].includes("before")));
  await page.evaluate(() => new Promise(resolve => {
    const key = Object.keys(localStorage).find(k => k.endsWith(":Alfa"));
    navigator.locks.request(key, () => new Promise(() => resolve(true)));
  }));
  await box.fill("after");
  const png = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=", "base64");
  await page.locator("main input[type=file]").setInputFiles({ name: "test.png", mimeType: "image/png", buffer: png });
  const image = page.locator(".composer .images img");
  await image.waitFor();
  await open("Beta");
  assert.equal(await box.inputValue(), "");
  await open("Alfa");
  assert.equal(await box.inputValue(), "after");
  assert(await page.evaluate(async () => (await navigator.locks.query()).pending.some(lock => lock.name.endsWith(":Alfa"))));
  await page.reload();
  await page.locator("main h1").filter({ hasText: "Alfa" }).waitFor();
  assert.equal(await box.inputValue(), "after");
  assert.equal(await image.getAttribute("src"), "data:image/png;base64," + png.toString("base64"));
  await page.waitForFunction(() => Object.keys(localStorage).some(k => k.endsWith(":Alfa") && JSON.parse(localStorage[k]).images.length === 1));
  console.log(name, "take back, last queued item and unrelated errors passed");
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try { await probe(await browser.newPage(), name); }
    finally { await browser.close(); }
    require("./probe-result.cjs")("take-back", name);
  }
})();
