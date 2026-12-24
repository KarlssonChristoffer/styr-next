// Run via node tests/withdraw-recovery.test.cjs --response with the built app, styrd and fake_claude.
// Use Chrome's Element Timing timestamps for painted text, not the time Playwright finds the node.
const assert = require("node:assert/strict");
const { setTimeout: sleep } = require("node:timers/promises");

function instrument() {
  const view = document.querySelector("main");
  let trial;
  window.arm = (type, text) => {
    trial = { type, text, answers: document.querySelectorAll(".view .row.answer").length };
    window.times = {};
  };
  document.addEventListener("click", e => {
    if (!trial || !e.target.closest(trial.type === "send" ? "button.send" : "button.thread")) return;
    trial.start = e.timeStamp;
  }, true);
  new MutationObserver(() => {
    if (!trial?.start) return;
    const mark = (el, label) => {
      if (el?.textContent.trim() && !el.hasAttribute("elementtiming")) el.setAttribute("elementtiming", label);
    };
    if (!window.times.own) {
      const row = [...view.querySelectorAll(".view .mine .box p")].find(p => p.textContent === trial.text);
      mark(row, "own");
    }
    if (trial.type === "send" && !window.times.agent) {
      const answer = view.querySelectorAll(".view .row.answer")[trial.answers];
      mark(answer?.querySelector(".block p"), "agent");
    }
  }).observe(document.querySelector("main"), { subtree: true, childList: true, characterData: true });
  new PerformanceObserver(list => {
    for (const entry of list.getEntries()) {
      if (!trial?.start || entry.renderTime < trial.start || !entry.intersectionRect.height || !entry.intersectionRect.width) continue;
      window.times[entry.identifier] ??= entry.renderTime - trial.start;
    }
  }).observe({ type: "element" });
}

function report(label, values) {
  const sorted = [...values].sort((a,b) => a-b);
  const mid = sorted.length / 2;
  console.log(label, "ms", JSON.stringify(values.map(n => +n.toFixed(1))),
    "median", ((sorted[mid-1] + sorted[mid]) / 2).toFixed(1), "max", sorted.at(-1).toFixed(1));
}

module.exports = async function measure(browser, { api, token, origin }, cwd, windowOrigin, serve) {
  const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
  let stage = "setup";
  try {
    console.log(process.platform, browser.version(), "1440x900");
    const ids = [];
    const title = i => "Bench " + String(i).padStart(2, "0");
    for (let i = 0; i < 20; i++) {
      const thread = await api("threads", { cwd, text: title(i), images: [], uuid: crypto.randomUUID() });
      ids.push(thread.id);
    }
    async function idle(id) {
      for (let i = 0; i < 300; i++) {
        const { threads } = await api("state");
        if (threads.every(t => (id && t.id !== id) || t.state === "idle")) return;
        await sleep(50);
      }
      assert.fail("Agent did not finish");
    }
    await idle();
    assert.equal((await api("state")).threads.length, 20);
    await serve(context, [origin]);
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const errors = [];
    page.on("pageerror", e => errors.push(e.name));
    let reads = 0;
    page.on("request", r => {
      if (r.method() === "GET" && /\/api\/threads\/[^/?]+$/.test(r.url())) reads++;
    });
    let last = 0;
    page.on("websocket", ws => ws.on("framereceived", ({ payload }) => {
      const event = JSON.parse(payload);
      if (event.thread === ids[19] && event.t === "more") last = Date.now();
    }));
    async function streaming() {
      if (Date.now() - last > 200 && (await api("state")).threads.find(t => t.id === ids[19]).state === "idle") {
        await api("threads/" + ids[19] + "/send", { text: "lång", uuid: crypto.randomUUID(), images: [] });
      }
      for (let i = 0; i < 150 && Date.now() - last > 100; i++) await sleep(20);
      assert(Date.now() - last <= 100, "Missing background stream");
    }
    stage = "preload";
    await page.addInitScript(id => localStorage.open = id, ids[0]);
    await page.goto(windowOrigin + "/#port=" + new URL(origin).port + "&token=" + token);
    const select = i => page.locator("nav button.thread").filter({ hasText: title(i) });
    await page.locator(".view .row.answer").first().waitFor();
    await page.evaluate(() => document.fonts.ready);
    for (const i of [1, 2, 0]) {
      await select(i).click();
      await page.locator(".view .mine .box p").filter({ hasText: title(i) }).waitFor();
    }
    await page.evaluate(instrument);
    // Warm threads 0 and 1 are kept short. Sends accumulate separately in 2 and 3.
    const search = page.getByLabel("Search threads");
    for (const filter of [false, true]) {
      if (filter) {
        const found = page.waitForResponse(r => r.url().includes("/api/search?") && r.status() === 200);
        await search.fill("Bench");
        await found;
        await sleep(100);
      }
      const suffix = filter ? "filtered" : "unfiltered";
      const times = [];
      const before = reads;
      for (let i = 0; i < 10; i++) {
        const target = i % 2 ? 0 : 1;
        stage = "switch " + suffix + " " + i;
        await streaming();
        await page.evaluate(value => window.arm("switch", value), title(target));
        await select(target).click();
        await page.waitForFunction(() => window.times.own !== undefined);
        times.push(await page.evaluate(() => window.times.own));
      }
      assert.equal(reads, before, "A switch fetched cold history");
      report("switch " + suffix, times);
      const target = filter ? 3 : 2;
      await select(target).click();
      await page.locator(".view .mine .box p").filter({ hasText: title(target) }).waitFor();
      const own = [], agent = [];
      for (let i = 0; i < 10; i++) {
        stage = "send " + suffix + " " + i;
        const message = "Turn " + suffix + " " + i;
        await page.locator("main .composer textarea").fill(message);
        await streaming();
        await page.evaluate(value => window.arm("send", value), message);
        await page.locator("main button.send").click();
        await page.waitForFunction(() => window.times.own !== undefined && window.times.agent !== undefined);
        const t = await page.evaluate(() => window.times);
        own.push(t.own);
        agent.push(t.agent);
        await idle(ids[target]);
        await page.locator(".view .row.turn").nth(i + 1).waitFor();
      }
      report("send " + suffix, own);
      report("agent " + suffix, agent);
      await select(0).click();
      await page.locator(".view .mine .box p").filter({ hasText: title(0) }).waitFor();
    }
    assert.deepEqual(errors, []);
  } catch (e) {
    console.error(stage, e.name, e.stack.split("\n").filter(s => s.includes("response.cjs:")).join("\n"));
    throw e;
  } finally { await context.close(); }
};
