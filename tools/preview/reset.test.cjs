// Run from the repository root after preparing the preview in app/dist. No listener or installed app.
const { engines, launch } = require("../../tests/setup.cjs");
const { createHash } = require("node:crypto");
const assert = require("node:assert/strict");
const path = require("node:path");

const scope = createHash("sha256").update("demo").digest("hex");
const key = "thread-draft:" + scope + ":chat";
const origin = "http://127.0.0.1:1430";

async function resetHint(page) {
  const button = page.getByRole("button", { name: "Reset", exact: true });
  const hint = "Backup images and copies in other tabs may remain.";
  const sizes = [[1366,820], [320,568], [390,844], [430,932], [320,300], [480,320], [568,320], [601,350],
    [320,300,1.25], [320,300,1,24], [320,568,1.25], [320,568,1,24], [568,320,1.25], [568,320,1,24]];
  for (const [width, height, zoom = 1, font] of sizes) {
    const size = width + "x" + height + " zoom " + zoom + " font " + (font ?? "default");
    await page.locator("#demo").evaluate((bar, { zoom, font }) => {
      bar.style.zoom = zoom;
      bar.style.fontSize = font ? font + "px" : "";
    }, { zoom, font });
    await page.setViewportSize({ width, height });
    const narrow = width <= 760;
    // The window has a switch of its own below 552 pixels. Two would disagree about which pane shows.
    assert.equal(await page.locator(".app > .switch").isVisible(), false, "One switch at " + size);
    assert.equal(await page.locator("#switch").isVisible(), narrow, "The preview's own switch at " + size);
    await page.locator(narrow ? "#switch" : "nav button.new").focus();
    await page.keyboard.press(narrow ? "Tab" : "Shift+Tab");
    assert(await button.evaluate(el => el === document.activeElement), "Reach Reset by keyboard at " + width);
    const description = await button.getAttribute("aria-describedby");
    assert(description, "Describe what Reset leaves behind");
    const note = page.locator("#" + description);
    assert(await note.isVisible(), 'Show the Reset note at ' + width);
    assert.equal(await note.innerText(), hint);
    // Zoom gives the bar a fractional width, like 568 / 1.25 = 454.4. WebKit rounds its scrollWidth up and its clientWidth down.
    assert(await note.evaluate((el, zoom) => {
      const bar = el.closest("#demo");
      const bounds = bar.getBoundingClientRect();
      const range = document.createRange();
      range.selectNodeContents(el);
      return bar.scrollWidth <= Math.ceil(bounds.width / zoom) && [...range.getClientRects()].every(r =>
        r.left >= 0 && r.right <= innerWidth && r.top >= bounds.top && r.bottom <= bounds.bottom &&
        [r.left + 1, r.right - 1].every(x => el.contains(document.elementFromPoint(x, r.y + r.height / 2))));
    }, zoom), "Read the entire Reset note at " + size);
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done()))));
    for (const target of ["#reset", ...(narrow ? ["#switch"] : []), "main .view", "main .composer textarea"]) {
      assert(await page.locator(target).evaluate(el => {
        const r = el.getBoundingClientRect();
        return r.height >= 20 && r.top >= 0 && r.bottom <= innerHeight + 1 &&
          el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      }), target + " must stay reachable at " + size);
    }
  }
  await page.locator("#demo").evaluate(bar => bar.removeAttribute("style"));
  await page.setViewportSize({ width: 1366, height: 820 });
}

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
  if (reset) await resetHint(page);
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
  for (const name of engines()) {
    const browser = await launch(name);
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
    if (!process.exitCode) require("../../tests/probe-result.cjs")("preview-reset", name);
  }
})();
