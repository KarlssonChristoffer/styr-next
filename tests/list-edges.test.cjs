// The open thread stays clear of the headings that stick to the edges of the list, and a long folder name stays in its button.
// Port-free, against the built window. Run from the repository root, with "chrome" to run only that one.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium, firefox, webkit } = require("playwright-core");

const origin = "http://127.0.0.1:1430";
const now = Date.now();
const long = "customer-invoice-reconciliation-service-for-the-nordic-region-with-a-name-that-never-seems-to-end";
const folders = ["/tmp/" + long, "ssh://build-server/home/dev/" + long, "/tmp/" + long.replaceAll("-", ""), "/tmp/shipping-api_project"];
const states = [...Array(9).fill("working"), ...Array(9).fill("idle")];
const threads = states.map((state, i) => ({ id: "t" + i, title: "Thread " + i, cwd: "/tmp/short", created: now - i * 1000, updated: now - i * 1000, state,
  activity: state === "working" ? { phase: "waiting", since: now } : null }));

async function open(browser, viewport, list, current, folder = folders[0]) {
  const page = await browser.newPage({ viewport });
  page.setDefaultTimeout(10000);
  await page.addInitScript(([folder, current]) => {
    localStorage.folder = folder;
    if (current) localStorage.open = current;
  }, [folder, current]);
  await page.routeWebSocket("**/ws", ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))));
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads: list, folders, decision_ids: 1, claude: true } });
    if (/^\/api\/threads\/t\d+$/.test(url.pathname)) return route.fulfill({ json: { rev: 1, items: [] } });
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto(origin + "/#port=1430&token=fixture");
  await page.evaluate(() => document.fonts.ready);
  return page;
}

/** Opens each thread as a restart does, and gives those that something covers at the top or bottom edge. */
async function covered(browser) {
  const hidden = [];
  for (const { id, title } of threads) {
    const page = await open(browser, { width: 1000, height: 660 }, threads, id);
    const row = page.locator("nav .thread.here").filter({ hasText: title });
    await row.waitFor();
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    const seen = await row.evaluate(el => {
      const r = el.getBoundingClientRect();
      return [r.top + 2, r.bottom - 2].every(y => el.contains(document.elementFromPoint(r.left + r.width / 2, y)));
    });
    if (!seen) hidden.push(title);
    await page.close();
  }
  return hidden;
}

/** The buttons for choosing a folder whose name reaches outside them, or loses the tails of its letters. */
async function outside(browser, width, folder) {
  const page = await open(browser, { width, height: 820 }, [], null, folder);
  await page.locator(".recent button").first().waitFor();
  const found = await page.evaluate(() => [...document.querySelectorAll(".where .trigger, .recent button")].flatMap(button => {
    const r = button.getBoundingClientRect();
    const words = document.createTreeWalker(button, NodeFilter.SHOW_TEXT);
    const range = document.createRange();
    const bad = [];
    for (let text; (text = words.nextNode());) {
      if (!text.data.trim()) continue;
      range.selectNodeContents(text);
      const t = range.getBoundingClientRect();
      const cut = getComputedStyle(text.parentElement).overflowX === "hidden" ? text.parentElement.getBoundingClientRect() : t;
      if (t.top < r.top || t.bottom > r.bottom || cut.right > r.right || r.right > innerWidth ||
        text.parentElement.scrollHeight > text.parentElement.clientHeight && getComputedStyle(text.parentElement).overflowY === "hidden") bad.push(text.data.slice(0, 30));
    }
    return bad;
  }));
  await page.close();
  return found;
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    if (process.argv[2] === "chrome" && name !== "chrome") continue;
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      const names = {};
      for (const width of [1400, 760, 500, 380]) {
        names[width] = [...await outside(browser, width, folders[0]), ...await outside(browser, width, folders.at(-1))];
      }
      assert.deepEqual({ covered: await covered(browser), names }, { covered: [], names: { 1400: [], 760: [], 500: [], 380: [] } });
      console.log(name, "the open thread is in sight and long folder names stay in their buttons");
    } finally { await browser.close(); }
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
