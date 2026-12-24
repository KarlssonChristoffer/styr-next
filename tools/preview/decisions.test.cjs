// Run against a prepared preview. Serve only local assets and fail on any network escape.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const origin = "http://127.0.0.1:1430";

async function longCommand(page) {
  const command = "tail -n 20 /" + "very-long-backup-directory/".repeat(22) + "LAST.log";
  await page.goto(origin);
  // Change this tab's example only, before the window reads the thread.
  await page.evaluate(text => { talks.review.at(-1).input.command = text; }, command);
  await page.locator("button.thread").filter({ hasText: "Review backup job" }).first().click();
  const pre = page.locator(".ask pre");
  await pre.waitFor();
  await page.evaluate(() => document.fonts.ready);
  assert.equal(await pre.textContent(), command);
  const failures = [];
  for (const [width, height] of [[1366,820],[1366,450],[390,844],[390,420],[430,932],[430,470],[320,568],[320,300]]) {
    await page.setViewportSize({ width, height });
    const ok = await pre.evaluate(async el => {
      const area = el.closest(".what");
      const buttons = [...document.querySelectorAll(".ask footer button")];
      function visible(node) {
        const r = node.getBoundingClientRect();
        return [r.top + 2, r.bottom - 2].every(y => node.contains(document.elementFromPoint(r.left + r.width / 2, y)));
      }
      function readable(index) {
        const range = document.createRange();
        range.setStart(el.firstChild, index);
        range.setEnd(el.firstChild, index + 1);
        const r = range.getBoundingClientRect();
        return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      }
      area.scrollTop = 0;
      const first = readable(0);
      area.scrollTop = area.scrollHeight;
      if (!first || !readable(el.textContent.length - 1) || area.scrollWidth > area.clientWidth + 1 ||
          buttons.length !== 2 || !buttons.every(visible) || !visible(document.querySelector(".composer textarea"))) return false;
      // A hint appearing on focus must not move the button out from under a press.
      const button = buttons[0];
      const r = button.getBoundingClientRect();
      button.focus({ preventScroll: true });
      await new Promise(resolve => requestAnimationFrame(resolve));
      const stable = button.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      button.blur();
      return stable;
    });
    if (!ok) failures.push([width, height]);
  }
  assert.deepEqual(failures, [], "Keep both buttons visible while reading the whole command at " + JSON.stringify(failures));
}

async function decisions(page) {
  const unexpected = [];
  page.setDefaultTimeout(5000);
  await page.routeWebSocket("**/*", socket => { unexpected.push("socket"); return socket.close(); });
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin || route.request().method() !== "GET" || url.pathname.startsWith("/api/")) {
      unexpected.push("request");
      return route.abort();
    }
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  const ask = () => page.evaluate(async () => {
    const result = await fetch(location.origin + "/api/threads/review", { method: "GET" });
    return (await result.json()).items.find(item => item.kind === "ask");
  });
  const rejected = async (request, route) => {
    const status = await page.evaluate(async ({ request, route }) => {
      const result = await fetch(location.origin + "/api/threads/review/" + route, {
        method: "POST", body: JSON.stringify({ request, choice: "allow" })
      });
      return result.status;
    }, { request, route });
    assert.ok(status >= 400 && status < 500, "Reject stale or missing decision ID");
  };
  let stale = "wrong";
  for (const [label, status] of [["Allow once", "allowed"], ["Deny command", "denied"]]) {
    await page.goto(origin);
    await page.locator("button.thread").filter({ hasText: "Review backup job" }).first().click();
    const button = page.getByRole("button", { name: new RegExp(label) }).first();
    await button.waitFor();
    const current = await ask();
    assert.equal(current.status, "open");
    for (const route of ["v1/answer", "answer"]) {
      await rejected(stale, route);
      await rejected(undefined, route);
    }
    assert.deepEqual(await ask(), current);
    // The card ignores clicks during its first 400 ms.
    await page.waitForTimeout(500);
    await button.click();
    await page.getByText("No command ran.", { exact: false }).first().waitFor();
    assert.equal((await ask()).status, status);
    await rejected(current.request, "v1/answer");
    assert.equal((await ask()).status, status);
    stale = current.request;
  }
  await longCommand(page);
  assert.deepEqual(unexpected, []);
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      await decisions(await browser.newPage());
      console.log(name, "Allow once, Deny command, invalid and stale decisions, no network");
    } catch (error) {
      console.error(name, error.message);
      process.exitCode = 1;
    } finally { await browser.close(); }
  }
})();
