// Port-free visual regression for the built approval window. Run from the repository root.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium, firefox, webkit } = require("playwright-core");

const sizes = [[1360, 850], [3440, 1320], [760, 480]];
const command = "tail -n 20 backup.log";
const now = Date.now();
const base = { cwd: "/tmp/styr-next", created: now, updated: now, state: "idle" };
const threads = [
  { ...base, id: "review", title: "Granska backupjobbet", state: "needs_you",
    wants: { what: "permission", tool: "Bash", text: command } },
  { ...base, id: "reply", title: "Granska loggningen", unread: true },
  { ...base, id: "running", title: "Prova omstart på Windows", state: "working", activity: { phase: "thinking", since: now } },
  { ...base, id: "draft", title: "Behåll utkast vid trådbyte", updated: now - 180000 },
  { ...base, id: "long", title: "Långa konversationer", updated: now - 240000 },
];
const items = [
  { id: 1, ts: now, kind: "user", uuid: "request", images: [], status: "read", text: "Kontrollera nattens säkerhetskopia." },
  { id: 2, ts: now, kind: "text", done: true, text: "Jag vill läsa de sista 20 raderna i rapporten." },
  { id: 3, ts: now, kind: "ask", request: "test", status: "open", what: "permission", tool: "Bash", input: { command }, rules: [] },
];

async function probe(page, name) {
  const answers = [];
  page.on("request", r => {
    if (new URL(r.url()).pathname.endsWith("/answer")) answers.push(r.postDataJSON().choice);
  });
  page.setDefaultTimeout(20000);
  await page.routeWebSocket("**/ws", ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))));
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads, folders: [], claude: true } });
    if (url.pathname.startsWith("/api/threads/")) {
      return route.fulfill({ json: { rev: 1, items: url.pathname.endsWith("/review") ? items : [] } });
    }
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    if (url.origin !== "http://127.0.0.1:1430") return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
  const row = id => page.locator("nav .thread").filter({ hasText: threads.find(t => t.id === id).title });
  await row("review").click();
  await page.locator(".ask pre").waitFor();
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.fonts.ready);
  for (const [width, height] of sizes) {
    await page.setViewportSize({ width, height });
    if (process.env.SHOTS) await page.screenshot({ path: process.env.SHOTS + "-" + name + "-" + width + ".png" });
  }
  const style = (el, prop) => el.evaluate((node, key) => getComputedStyle(node)[key], prop);
  for (const [selector, prop] of [[".thread.here","backgroundColor"],[".head.you","color"],[".decision","borderTopColor"],
    [".ask","backgroundColor"],[".ask h2","color"],[".ask pre","color"]]) {
    const rgb = (await style(page.locator(selector), prop)).match(/\d+/g).slice(0, 3).map(Number);
    assert(Math.max(...rgb) - Math.min(...rgb) <= 4, selector + " must be neutral");
  }
  assert.match(await row("reply").innerText(), /Svar att läsa/);
  assert.match(await row("running").innerText(), /Tänker/);
  assert.notEqual(await style(page.locator(".ask .main"), "backgroundColor"), await style(page.locator(".ask .quiet"), "backgroundColor"));
  for (const [width, height] of sizes) {
    await page.setViewportSize({ width, height });
    if (width >= 1360) {
      const current = row("review");
      const project = await current.locator(".project").boundingBox();
      const status = await current.locator(".meta").boundingBox();
      assert(Math.abs(project.y - status.y) < 3, "Short status fits beside its project");
      const weight = id => style(row(id).locator(".title"), "fontWeight").then(Number);
      assert(await weight("review") > await weight("draft"), "Selected title stands out without colour");
      const left = await page.locator("main > header .names, .view .row.answer, .decision, .composer")
        .evaluateAll(els => els.map(el => el.getBoundingClientRect().left));
      assert.equal(left.length, 4);
      assert(Math.max(...left) - Math.min(...left) <= 2, "One reading column");
      assert.match(await page.locator(".now .stop").innerText(), /Stoppa agenten/);
    }
    for (const id of ["review", "reply", "running"]) {
      const lamp = await row(id).locator(".signal").boundingBox();
      const bounds = await row(id).boundingBox();
      assert(lamp.width <= 12 && bounds.x + bounds.width - lamp.x < 32, id + " status on the right");
    }
    for (const button of await page.locator(".ask footer button").all()) {
      const rect = await button.boundingBox();
      assert(rect.x + rect.width <= width && rect.y + rect.height <= height);
    }
  }
  await page.locator(".foot textarea").focus();
  await page.keyboard.press("ArrowUp");
  assert.match(await page.locator(".ask .marked.main").innerText(), /Neka/);
  await page.keyboard.press("Escape");
  // Wait past the card's accidental input guard before checking the actual decision.
  await page.waitForTimeout(450);
  await page.locator(".ask footer button").first().focus();
  await page.keyboard.press("ArrowUp");
  assert.match(await page.locator(".ask .marked").innerText(), /Neka/);
  await page.keyboard.press("Escape");
  assert(await page.locator(".foot textarea").evaluate(el => el === document.activeElement), "Escape clears decision focus");
  await page.keyboard.press("Enter");
  await page.locator(".ask footer button").first().focus();
  await page.keyboard.press("ArrowUp");
  const sent = page.waitForRequest("**/answer");
  await page.keyboard.press("Enter");
  assert.equal((await sent).postDataJSON().choice, "deny");
  assert.deepEqual(answers, ["deny"]);
  const selection = await style(row("review"), "backgroundColor");
  await row("running").click();
  assert.equal(await style(row("running"), "backgroundColor"), selection);
  await page.keyboard.press("Control+k");
  await page.keyboard.press("Tab");
  assert(await row("review").evaluate(el => el.matches(":focus-visible") && getComputedStyle(el).outlineStyle !== "none"));
  console.log(name, "neutral selections, approval, focus and status placement passed at all three widths");
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    if (process.argv[2] === "chrome" && name !== "chrome") continue;
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try { await probe(await browser.newPage(), name); }
    finally { await browser.close(); }
  }
})();
