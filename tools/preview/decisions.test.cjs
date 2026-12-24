// Run against a prepared preview. Serve only local assets and fail on any network escape.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const origin = "http://127.0.0.1:1430";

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
