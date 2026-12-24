// Run from the repository root after preparing the preview in app/dist. No listener or installed app.
const { chromium, firefox, webkit } = require("playwright-core");
const { createHash } = require("node:crypto");
const assert = require("node:assert/strict");
const path = require("node:path");

const scope = createHash("sha256").update("demo").digest("hex");
const key = "thread-draft:" + scope + ":chat";
const origin = "http://127.0.0.1:1430";

async function probe(page, reset) {
  page.setDefaultTimeout(6000);
  await page.routeWebSocket("**/*", socket => socket.close());
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin) return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto(origin);
  const box = page.locator("main .composer textarea");
  await box.waitFor();
  // Block the first write. There must be no previous record, so pagehide can save a checkpoint.
  await page.evaluate(key => new Promise(resolve => {
    for (const storage of [localStorage, sessionStorage]) {
      storage.setItem("thread-draft:other:chat", "keep");
      storage.setItem("other", "keep");
    }
    localStorage.setItem(key.replace("thread-draft:", "server-outgoing:"), "sample");
    localStorage.setItem("outgoing:unknown", "keep");
    localStorage.setItem("server-outgoing:other:sample", "keep");
    localStorage.setItem(key.replace(":chat", ":work"), JSON.stringify({ text: "saved", images: [], pending: [] }));
    navigator.locks.request(key, () => new Promise(() => resolve(true)));
  }), key);
  await box.fill("pending sample");
  await page.waitForFunction(async key => (await navigator.locks.query()).pending.some(lock => lock.name === key), key);
  assert.equal(await page.evaluate(key => localStorage.getItem(key), key), null);
  if (reset) {
    await page.locator("main .composer input[type=file]").setInputFiles({
      name: "test.gif", mimeType: "image/gif", buffer: Buffer.from("R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==", "base64")
    });
    await page.waitForFunction(key => Object.hasOwn(history.state?.styrImages ?? {}, key), key);
    await page.evaluate(key => {
      const other = { "thread-draft:other:chat": "keep" };
      history.replaceState({
        ...history.state, unrelated: "keep",
        styrImages: { ...history.state.styrImages, ...other },
        styrCleared: { [key.replace(":chat", ":work")]: "sample", ...other }
      }, "");
    }, key);
    // Inspect before startup consumes the clear marker.
    await page.addInitScript(() => { window.initialHistory = history.state; });
    await Promise.all([page.waitForEvent("load"), page.locator("#reset").click()]);
  } else {
    await page.reload();
  }
  await box.waitFor();
  const read = () => page.evaluate(key => ({
    text: document.querySelector("main .composer textarea").value,
    other: [localStorage, sessionStorage].flatMap(s => [s.other, s["thread-draft:other:chat"]]),
    legacy: localStorage.getItem("outgoing:unknown"),
    unrelated: localStorage.getItem("server-outgoing:other:sample"),
    outgoing: !!localStorage.getItem(key.replace("thread-draft:", "server-outgoing:")),
    saved: !!localStorage.getItem(key.replace(":chat", ":work")),
    checkpoint: sessionStorage.getItem(key),
  }), key);
  const expected = { text: reset ? "" : "pending sample", other: Array(4).fill("keep"), legacy: "keep", unrelated: "keep", saved: !reset, outgoing: !reset, checkpoint: null };
  assert.deepEqual(await read(), expected);
  if (reset) {
    const warning = page.getByText("Storage was full.", { exact: false });
    const firstWarning = await warning.isVisible();
    const initial = await page.evaluate(() => window.initialHistory);
    await page.reload();
    await box.waitFor();
    assert.deepEqual([firstWarning, await warning.isVisible()], [false, false], "Storage warning after Reset and reload");
    const other = { "thread-draft:other:chat": "keep" };
    assert.deepEqual(initial, { unrelated: "keep", styrImages: other, styrCleared: other });
    assert.deepEqual(await read(), expected);
    assert.equal(await page.evaluate(key => localStorage.getItem(key), key), null);
  }
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      for (const reset of [false, true]) {
        const page = await browser.newPage();
        try {
          await probe(page, reset);
          console.log(name, reset ? "Reset cleared the pending draft" : "Reload restored the pending draft");
        } catch (error) {
          console.error(name, error.message);
          process.exitCode = 1;
        } finally { await page.close(); }
      }
    } finally { await browser.close(); }
  }
})();
