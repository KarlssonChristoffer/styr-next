// Pressing Deny must never move it before release. Port-free, against the built window. Run from the repository root.
// A single width depends on the font. Sweep instead, so some widths have the last button only just wrapping.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium, firefox, webkit } = require("playwright-core");

const origin = "http://127.0.0.1:1430";
const now = Date.now();
const command = "tail -n 20 backup.log";
const rules = [{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: "tail:*" }] }];
const thread = { id: "review", title: "Review backup job", cwd: "/tmp/styr-next", created: now, updated: now, state: "needs_you",
  wants: { what: "permission", tool: "Bash", text: command } };

async function open(browser, rules) {
  const page = await browser.newPage({ viewport: { width: 1000, height: 820 } });
  page.setDefaultTimeout(10000);
  await page.routeWebSocket("**/ws", ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))));
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads: [thread], folders: [], decision_ids: 1, claude: true } });
    if (url.pathname === "/api/threads/review") return route.fulfill({ json: { rev: 1, items: [
      { id: 1, ts: now, kind: "ask", request: "test", status: "open", what: "permission", tool: "Bash", input: { command }, rules },
    ] } });
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto(origin + "/#port=1430&token=fixture");
  await page.locator("nav .thread").click();
  await page.locator(".ask footer button").first().waitFor();
  await page.evaluate(() => document.fonts.ready);
  return page;
}

/** Narrows the decision's own controls a pixel at a time and lists the widths where focus moves or resizes a button. */
const moved = page => page.evaluate(async () => {
  const footer = document.querySelector(".ask footer");
  const buttons = [...footer.querySelectorAll("button")];
  const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
  // Row and size within the controls.
  const layout = () => {
    const top = footer.getBoundingClientRect().top;
    return JSON.stringify(buttons.map(b => {
      const r = b.getBoundingClientRect();
      return [r.left, r.top - top, r.width, r.height].map(Math.round);
    }));
  };
  const rows = new Set();
  const widths = [];
  for (let width = 620; width >= 240; width--) {
    footer.style.width = width + "px";
    document.activeElement?.blur();
    await frame();
    const before = layout();
    rows.add(new Set(buttons.map(b => b.offsetTop)).size);
    buttons.at(-1).focus({ preventScroll: true });
    await frame();
    if (layout() !== before) widths.push(width);
  }
  document.activeElement?.blur();
  footer.style.width = "";
  return { buttons: buttons.length, wraps: rows.size > 1, widths };
});

/** The tightest width where Deny has wrapped is where losing any width would pull it back up. */
async function press(page) {
  await page.evaluate(async () => {
    const footer = document.querySelector(".ask footer");
    const [deny, before] = [...footer.querySelectorAll("button")].reverse();
    let width = 620;
    do footer.style.width = --width + "px"; while (width > 240 && deny.offsetTop === before.offsetTop);
  });
  // The card ignores clicks during its first 400 ms.
  await page.waitForTimeout(450);
  const answers = [];
  page.on("request", r => { if (new URL(r.url()).pathname.endsWith("/answer")) answers.push(r.postDataJSON().choice); });
  const box = await page.getByRole("button", { name: /^Deny command/ }).boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  await page.waitForTimeout(50);
  await page.mouse.up();
  await page.waitForTimeout(200);
  return answers;
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    if (process.argv[2] === "chrome" && name !== "chrome") continue;
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      const results = await Promise.all([rules, []].map(async set => {
        const page = await open(browser, set);
        return { ...await moved(page), answers: await press(page) };
      }));
      assert.deepEqual(results, [3, 2].map(buttons => ({ buttons, wraps: true, widths: [], answers: ["deny"] })));
      console.log(name, "Deny keeps its place and size when pressed, with two and three buttons");
    } finally { await browser.close(); }
  }
})();
