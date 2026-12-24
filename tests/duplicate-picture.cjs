// Run from the repo root after building and preparing the static preview.
// Requires full Chromium with unpacked extension support. A fresh headless
// profile loads only this test worker, which invokes the browser's own
// tabs.duplicate. No script copies or seeds session storage or history.
const { engines, playwright } = require("./setup.cjs");
const { mkdtempSync, readFileSync, writeFileSync, mkdirSync, existsSync, rmSync } = require("node:fs");
const path = require("node:path");
const assert = require("node:assert/strict");
const origin = "http://127.0.0.1:1430";
const root = path.resolve("app/dist");
// A prepared preview of an earlier commit, for tabs left open across an update.
const older = process.env.OLDER_DIST && path.resolve(process.env.OLDER_DIST);
const scope = require("node:crypto").createHash("sha256").update("demo").digest("hex");
const attachment = () => Buffer.concat([Buffer.from("R0lGODlhAQABAIAAAAD/AP///ywAAAAAAQABAAACAUwAOw==", "base64"),
  require("node:crypto").randomBytes(5 * 1024 * 1024 - 64)]);
const box = p => p.locator("main .composer textarea");
const picture = p => p.locator(".recovery img");
async function show(page) {
  await page.goto(origin);
  await box(page).waitFor();
}
async function save(page, text) {
  await box(page).fill(text);
  await page.waitForFunction(t => Object.keys(localStorage).some(k => k.endsWith(":chat") && JSON.parse(localStorage[k]).text === t), text);
}
const files = list => list.map((buffer, i) => ({ name: "test" + i + ".gif", mimeType: "image/gif", buffer }));
async function verify(page, bytes) {
  const list = [bytes].flat();
  await box(page).waitFor();
  assert.equal(await page.locator(".recovery pre").innerText(), "local");
  assert.equal(await picture(page).count(), list.length, "Missing picture");
  assert(await picture(page).evaluateAll((all, expected) => all.every((el, i) => el.src.split(",")[1] === expected[i]),
    list.map(b => b.toString("base64"))), "Changed bytes");
  assert(await page.locator("main button.send").isDisabled());
  await box(page).press("Enter");
}
async function dismiss(page) {
  await page.getByRole("button", { name: "Dismiss local copy" }).click();
  await page.waitForFunction(() => !Object.keys(sessionStorage).some(k => /^thread-draft:[0-9a-f]+:(copy:)?chat$/.test(k)));
}
async function counts(page, seed = false) {
  return page.evaluate(({ scope, seed }) => new Promise((resolve, reject) => {
    const open = indexedDB.open("styr-pictures:" + scope);
    open.onsuccess = () => {
      const db = open.result;
      const tx = db.transaction("pictures", "readwrite");
      const store = tx.objectStore("pictures");
      if (seed) store.put("unused", "control");
      const ids = store.getAllKeys();
      tx.oncomplete = () => {
        db.close();
        resolve({ count: ids.result.length, control: ids.result.includes("control"),
          pins: Object.keys(localStorage).filter(k => k.includes(":picture-pin:")).length });
      };
      tx.onabort = () => reject(tx.error);
    };
    open.onerror = () => reject(open.error);
  }), { scope, seed });
}
// Attach pictures to a stale draft, so only this tab's recovery holds them.
async function attach(page, list) {
  await box(page).fill("local");
  await page.locator(".composer input[type=file]").setInputFiles(files(list));
  await page.waitForFunction(n => Object.keys(sessionStorage).some(k => k.endsWith(":copy:chat") && JSON.parse(sessionStorage[k]).images.length === n), list.length);
}
async function size(page) {
  return page.evaluate(scope => new Promise((resolve, reject) => {
    const open = indexedDB.open("styr-pictures:" + scope);
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      let units = 0;
      open.result.transaction("pictures").objectStore("pictures").openCursor().onsuccess = ({ target: { result: row } }) => {
        if (row) {
          units += row.value.length;
          return row.continue();
        }
        open.result.close();
        const pins = Object.keys(localStorage).filter(k => k.includes(":picture-pin:"));
        resolve({ units, pinUnits: pins.reduce((sum, k) => sum + k.length + localStorage[k].length, 0) });
      };
    };
  }), scope);
}
// Leave no room for even one more short entry, nor the reserve for pins.
async function fill(page) {
  await page.evaluate(() => {
    localStorage.removeItem("styr-picture-reserve-v1");
    for (let size = 1024 * 1024; size > 0; size = Math.floor(size / 2)) {
      try {
        for (;;) localStorage.setItem("fill-" + localStorage.length, "x".repeat(size));
      } catch (e) {
        if (e.name !== "QuotaExceededError") throw e;
      }
    }
  });
}
async function empty(page) {
  await page.evaluate(() => Object.keys(localStorage).filter(k => k.startsWith("fill-")).forEach(k => localStorage.removeItem(k)));
}
async function run(order, dir, crowded) {
  // Without private room each picture stays pinned once, for a duplicate
  // nobody can see. Navigating or duplicating again must not add more.
  const kept = n => ({ count: crowded ? n : 0, control: false, pins: crowded ? n : 0 });
  let bytes = attachment();
  let posts = 0;
  const ext = path.join(dir, "worker");
  mkdirSync(ext);
  writeFileSync(path.join(ext, "manifest.json"), JSON.stringify({ manifest_version: 3, name: "Test tab duplication",
    version: "1.0", background: { service_worker: "worker.js" } }));
  writeFileSync(path.join(ext, "worker.js"), "chrome.runtime.onInstalled.addListener(() => {});");
  const ctx = await chromium.launchPersistentContext(path.join(dir, "profile"), {
    executablePath: process.env.CHROMIUM_EXE || chromium.executablePath(), headless: true,
    args: ["--headless=new", "--disable-extensions-except=" + ext, "--load-extension=" + ext]
  });
  ctx.setDefaultTimeout(10000);
  try {
    const worker = ctx.serviceWorkers()[0] || await ctx.waitForEvent("serviceworker");
    // Set before duplicating to keep the duplicate's own document from loading.
    let held;
    // Which build the next page load gets.
    let serving = order === "mixed" ? older : root;
    await ctx.route("**/*", async route => {
      const url = new URL(route.request().url());
      if (held && route.request().isNavigationRequest()) {
        const { reached, wait } = held;
        held = undefined;
        reached();
        await wait;
      }
      if (url.origin !== origin) return route.abort();
      if (["/prior", "/away"].includes(url.pathname)) return route.fulfill({ contentType: "text/html", body: "<p>Paused</p>" });
      // The older page asks for its own scripts, also after the update.
      if (url.pathname === "/" && serving === older) {
        return route.fulfill({ contentType: "text/html", body: readFileSync(path.join(older, "index.html"), "utf8").replaceAll(/(src|href)="\//g, '$1="/older/') });
      }
      const early = older && url.pathname.startsWith("/older/");
      const base = early ? older : root;
      const file = path.resolve(base, "." + (url.pathname === "/" ? "/index.html" : early ? url.pathname.slice(6) : url.pathname));
      return file.startsWith(base + path.sep) && existsSync(file) ? route.fulfill({ path: file }) : route.abort();
    });
    // The preview answers in the page, so count sends there instead of on the network.
    await ctx.exposeFunction("countPost", url => {
      if (/\/api\/threads(\/\w+\/send)?$/.test(new URL(url).pathname)) posts++;
    });
    await ctx.addInitScript(() => {
      let inner = window.fetch;
      Object.defineProperty(window, "fetch", { set(f) { inner = f; }, get: () => (url, options) => {
        if (options?.method === "POST") void window.countPost(String(url));
        return inner(url, options);
      } });
    });
    const [original] = ctx.pages();
    const writer = await ctx.newPage();
    await original.goto(origin + "/prior");
    await original.addInitScript(() => window.addEventListener("storage", e => {
      if (!sessionStorage.hears) e.stopImmediatePropagation();
    }, true));
    await show(original);
    await save(original, "initial");
    await show(writer);
    await save(writer, "shared");
    if (crowded) await original.evaluate(() => sessionStorage.setItem("other", "x".repeat(3 * 1024 * 1024)));
    await box(original).fill("local");
    await original.locator(".composer input[type=file]").setInputFiles({ name: "test.gif", mimeType: "image/gif", buffer: bytes });
    await original.waitForFunction(() => Object.keys(sessionStorage).some(k => k.endsWith(":copy:chat") && JSON.parse(sessionStorage[k]).images.length));
    await original.reload();
    await verify(original, bytes);
    await writer.close();
    if (crowded) assert.equal((await counts(original)).pins, 1, "Must exercise shared pins at quota");
    // Reclaim everything a sole fresh tab considers unused.
    async function collect() {
      const page = await ctx.newPage();
      await show(page);
      const left = await counts(page);
      await page.close();
      return left;
    }
    async function duplicate(source) {
      const opened = ctx.waitForEvent("page");
      await source.bringToFront();
      assert(await worker.evaluate(async () => {
        const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
        return (await chrome.tabs.duplicate(tab.id)).id !== tab.id;
      }));
      const copy = await opened;
      await copy.waitForURL(source.url());
      assert.equal(await copy.evaluate(() => history.length), await source.evaluate(() => history.length));
      return copy;
    }
    // Return, compare, dismiss and close. Then let another tab clean up.
    async function finish(page, how = "back") {
      if (how === "back") await page.goBack();
      else await show(page);
      await verify(page, bytes);
      await dismiss(page);
      await page.close();
      return collect();
    }
    // The running original dismisses and closes, and another tab cleans up,
    // before the duplicate has run any script.
    async function delayedDuplicate(source) {
      let release;
      const reached = new Promise(resolve => {
        held = { reached: resolve, wait: new Promise(done => { release = done; }) };
      });
      try {
        await source.bringToFront();
        await worker.evaluate(async () => {
          const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
          await chrome.tabs.duplicate(tab.id);
        });
        await reached;
        await verify(source, bytes);
        await dismiss(source);
        const collector = await ctx.newPage();
        await source.close();
        await show(collector);
        assert((await counts(collector, true)).control);
        await collector.reload();
        await box(collector).waitFor();
        assert(!(await counts(collector)).control, "Cleanup did not run");
        // The held duplicate is only announced once its document arrives.
        const opened = ctx.pages().find(p => p !== collector) ?? ctx.waitForEvent("page");
        release();
        const copy = await opened;
        await verify(copy, bytes);
        await copy.reload();
        await verify(copy, bytes);
        await collector.close();
        assert.equal(posts, 0, "Recovery must never send");
        await dismiss(copy);
        // The shared draft still goes out, once, when the user sends it.
        const text = await box(copy).inputValue();
        await box(copy).press("Enter");
        await copy.locator("main .row.mine").filter({ hasText: text }).waitFor();
        await copy.reload();
        await box(copy).waitFor();
        assert.equal(posts, 1);
        await copy.close();
        return collect();
      } finally { release(); }
    }
    if (order === "opened") {
      // The picture comes from the shared draft. Another window then changes
      // that draft before or after this one starts typing.
      await dismiss(original);
      for (const typed of [false, true]) {
        const [page, other] = [await ctx.newPage(), await ctx.newPage()];
        bytes = attachment();
        await show(other);
        const removed = other.locator(".composer .images button");
        while (await removed.count()) await removed.first().click();
        await other.locator(".composer input[type=file]").setInputFiles(files([bytes]));
        await save(other, "with picture " + typed);
        await other.waitForFunction(() => Object.keys(localStorage).some(k => k.endsWith(":chat") && JSON.parse(localStorage[k]).images.length === 1));
        await show(page);
        await page.locator(".composer .images img").waitFor();
        if (typed) await save(page, "first edit");
        await page.waitForTimeout(1500);
        await other.reload();
        await save(other, "changed elsewhere " + typed);
        await page.locator(".composer [role=alert]").filter({ hasText: "another window" }).waitFor();
        await page.waitForTimeout(1500);
        await box(page).fill("local");
        await page.waitForFunction(() => Object.keys(sessionStorage).some(k => k.endsWith(":copy:chat") && JSON.parse(sessionStorage[k]).text === "local"));
        await page.reload();
        await verify(page, bytes);
        await dismiss(page);
        const { pins } = await counts(page);
        console.log("opened, edited first:", typed, "exact bytes,", pins, "pins remain");
        assert.equal(pins, crowded ? 1 : 0);
        await other.locator(".composer .images button").click();
        await page.close();
        await other.close();
      }
      return;
    }
    if (order === "growth") {
      // Never duplicated. Each round attaches, recovers after a reload and dismisses.
      await dismiss(original);
      async function round(n, list) {
        await original.reload();
        const other = await ctx.newPage();
        await show(other);
        await save(other, "shared " + n);
        await other.close();
        await attach(original, bytes = list);
        await original.reload();
        await verify(original, bytes);
        await dismiss(original);
        await original.reload();
        await box(original).waitFor();
        const left = await counts(original);
        const { units, pinUnits } = await size(original);
        console.log("round", n, left.count, "pictures", (units / 2 ** 20).toFixed(1), "Mi base64 characters,", left.pins, "pins", pinUnits, "characters");
        return left;
      }
      const one = await round("one", [attachment()]);
      // The crowded setup already pinned its own picture.
      assert.equal(one.count, 2 * Number(crowded), "One picture");
      let last;
      for (let n = 1; n <= 3; n++) {
        last = await round(n, [attachment(), attachment()]);
        assert.equal(last.count, one.count + 2 * n, "Two pictures");
      }
      assert.deepEqual(await round("same", bytes), last, "The same pictures must not take more room");
      assert.equal(posts, 0);
      return;
    }
    if (order === "running" || order === "running-two") {
      if (order === "running-two") {
        // Two of these never fit in one tab's session storage, crowded or not.
        bytes = [bytes, attachment()];
        await dismiss(original);
        const other = await ctx.newPage();
        await original.reload();
        await show(other);
        await save(other, "newer shared");
        await other.close();
        await attach(original, bytes);
        await original.reload();
      }
      const left = await delayedDuplicate(original);
      console.log(order, "exact bytes,", left.count, "pictures", left.pins, "pins remain,", posts, "send");
      // In normal room both pictures share one pin. Crowded, the first already had its own.
      const count = order === "running-two" ? 2 : Number(crowded);
      assert.deepEqual(left, { count, control: false, pins: crowded ? count : count / 2 });
      return;
    }
    if (order === "cycles") {
      // One tab, never duplicated. Each round leaves with a new picture.
      for (let round = 1; round <= 3; round++) {
        if (round > 1) {
          const other = await ctx.newPage();
          await show(other);
          await save(other, "shared " + round);
          await other.close();
          bytes = attachment();
          await box(original).fill("local");
          await original.locator(".composer input[type=file]").setInputFiles({ name: "test.gif", mimeType: "image/gif", buffer: bytes });
          await original.waitForFunction(() => Object.keys(sessionStorage).some(k => k.endsWith(":copy:chat") && JSON.parse(sessionStorage[k]).images.length));
        }
        await original.goto(origin + "/away");
        await original.goBack();
        await verify(original, bytes);
        await dismiss(original);
        await original.goto(origin + "/away");
        const left = await collect();
        console.log("round", round, left.count, "pictures", left.pins, "pins");
        // Without private room, an unseen duplicate may need each picture.
        assert.deepEqual(left, kept(round), "Solo navigation");
        await show(original);
      }
      return;
    }
    if (order === "interrupted") {
      // Another tab holds the draft lock, so this edit never reaches the shared
      // draft. Then the shared draft moves on while the edit is away.
      await dismiss(original);
      await original.reload();
      const other = await ctx.newPage();
      await show(other);
      await other.evaluate(name => new Promise(ready => {
        void navigator.locks.request(name, () => new Promise(done => { window.release = done; ready(true); }));
      }), "thread-draft:" + scope + ":chat");
      bytes = attachment();
      await box(original).fill("local");
      await original.locator(".composer input[type=file]").setInputFiles({ name: "test.gif", mimeType: "image/gif", buffer: bytes });
      await original.locator(".composer .images img").waitFor();
      await original.goto(origin + "/away");
      await other.evaluate(() => window.release());
      await save(other, "newer shared");
      await other.close();
      const twin = await duplicate(original);
      await finish(original);
      const left = await finish(twin);
      console.log("interrupted save, exact bytes,", left.count, "pictures", left.pins, "pins remain");
      assert.deepEqual(left, kept(2));
      return;
    }
    if (order === "older-tab") {
      // The previous build removes its own pin on dismissal. A tab it left open
      // can do that while a duplicate already runs this build.
      const own = await original.evaluate(() => Object.keys(localStorage).filter(k => k.includes(":picture-pin:")));
      const twin = await duplicate(original);
      await verify(twin, bytes);
      await dismiss(original);
      await original.evaluate(keys => keys.forEach(k => localStorage.removeItem(k)), own);
      await original.close();
      await twin.goto(origin + "/away");
      await collect();
      await twin.goBack();
      await verify(twin, bytes);
      console.log("older tab dismissed, exact bytes");
      return;
    }
    if (order === "mixed" || order === "mixed-back") {
      // Two real builds at once: a tab left open across an update, or one that
      // still gets the older page from a cache. It releases its pin itself.
      const build = page => page.evaluate(() => document.querySelector("script[type=module]").src.includes("/older/"));
      serving = order === "mixed" ? root : older;
      const twin = await duplicate(original);
      assert.deepEqual([await build(original), await build(twin)], order === "mixed" ? [true, false] : [false, true]);
      await verify(twin, bytes);
      const [early, late] = order === "mixed" ? [original, twin] : [twin, original];
      await dismiss(early);
      await early.close();
      await late.goto(origin + "/away");
      // Both builds must leave the picture alone when they clean up.
      for (const next of [older, root]) {
        serving = next;
        const seed = await ctx.newPage();
        await show(seed);
        assert((await counts(seed, true)).control);
        await seed.close();
        assert(!(await collect()).control, "Cleanup did not run");
      }
      const left = await finish(late);
      console.log(order, "exact bytes,", left.count, "pictures", left.pins, "pins remain");
      assert.equal(left.count, Number(crowded));
      // An older build that never releases pins leaves its own as well.
      assert(crowded ? left.pins === 1 || left.pins === 2 : left.pins === 0);
      assert.equal(posts, 0);
      return;
    }
    if (order === "full") {
      // Two pictures never fit in the tab, and local storage has no room for a pin.
      await dismiss(original);
      await original.reload();
      const other = await ctx.newPage();
      await show(other);
      await save(other, "newer shared");
      const before = await counts(other);
      await fill(other);
      bytes = [attachment(), attachment()];
      await attach(original, bytes);
      await original.getByText(/could not save your latest edits/).waitFor();
      const warning = original.locator(".recovery").filter({ hasText: "Images not protected" });
      for (let i = 0; i < 2; i++) {
        await original.reload();
        await verify(original, bytes);
        assert.equal(await warning.count(), 1, "The warning disappeared on reload");
        assert.equal((await counts(original)).pins, before.pins);
      }
      // Room returns in another window. Nothing needs to be typed here.
      await original.evaluate(() => { sessionStorage.hears = "1"; });
      await empty(other);
      await warning.waitFor({ state: "detached" });
      assert.equal((await counts(original)).pins, before.pins + 1);
      await other.close();
      await original.goto(origin + "/away");
      await collect();
      await original.goBack();
      await verify(original, bytes);
      assert.equal(await warning.count(), 0);
      const kept = await counts(original);
      await box(original).focus();
      await original.reload();
      await verify(original, bytes);
      assert.deepEqual(await counts(original), kept, "Reloading must not add anything");
      assert.equal(posts, 0);
      console.log("full, warned twice, then protected with exact bytes,", kept.count, "pictures", kept.pins, "pins remain");
      return;
    }
    if (order === "full-new") {
      await dismiss(original);
      await original.reload();
      await box(original).waitFor();
      await fill(original);
      const start = original.locator("nav button.new");
      const warning = original.getByText("Draft not saved", { exact: true });
      await start.click();
      await original.getByRole("heading", { name: /New thread/ }).waitFor();
      await box(original).fill("first words");
      await original.locator(".composer input[type=file]").setInputFiles(files([bytes]));
      await original.locator(".composer .images img").waitFor();
      await warning.waitFor();
      for (let i = 0; i < 2; i++) {
        await original.reload();
        await box(original).waitFor();
        await start.click();
        await original.getByRole("heading", { name: /New thread/ }).waitFor();
        assert.equal(await box(original).inputValue(), "first words");
        const image = original.locator(".composer .images img");
        assert.equal(await image.count(), 1);
        assert(await image.evaluate((el, data) => el.src.endsWith(data), bytes.toString("base64")));
        await warning.waitFor({ timeout: 3000 });
      }
      await original.evaluate(() => { sessionStorage.hears = "1"; });
      const other = await ctx.newPage();
      await show(other);
      await empty(other);
      await warning.waitFor({ state: "detached" });
      await other.close();
      await original.reload();
      await box(original).waitFor();
      await start.click();
      await original.getByRole("heading", { name: /New thread/ }).waitFor();
      assert.equal(await box(original).inputValue(), "first words");
      assert.equal(await original.locator(".composer .images img").count(), 1);
      assert.equal(await warning.count(), 0);
      assert.equal(posts, 0);
      console.log("full, new thread warned twice, then saved");
      return;
    }
    if (["address", "address-clone", "later", "live", "three"].includes(order)) {
      let last = original;
      if (order === "live") {
        last = await duplicate(original);
        await verify(last, bytes);
        await dismiss(original);
        await original.close();
      }
      await last.goto(origin + "/away");
      let next = await duplicate(last);
      if (order === "address-clone") [last, next] = [next, last];
      const third = order === "three" && await duplicate(last);
      await finish(last, order.startsWith("address") ? "address" : "back");
      if (order === "later") {
        await next.goBack();
        await verify(next, bytes);
        await next.goto(origin + "/away");
        const again = await duplicate(next);
        await finish(next);
        next = again;
      }
      let left = await finish(next);
      if (third) left = await finish(third);
      console.log(order, "exact bytes,", left.count, "pictures", left.pins, "pins remain");
      assert.deepEqual(left, kept(1));
      return;
    }
    if (order === "fresh") {
      for (let i = 0; i < 4; i++) {
        await original.goto(origin + "/away");
        await show(original);
        await verify(original, bytes);
      }
      await dismiss(original);
      await original.reload();
      await box(original).waitFor();
      const left = await counts(original);
      assert.deepEqual(left, kept(1));
      console.log("four navigations,", left.count, "pictures", left.pins, "pins remain");
      return;
    }
    await original.goto(origin + "/away");
    const opened = ctx.waitForEvent("page");
    assert(await worker.evaluate(async () => {
      const [source] = await chrome.tabs.query({ active: true, currentWindow: true });
      const duplicate = await chrome.tabs.duplicate(source.id);
      return duplicate.id !== source.id;
    }));
    const clone = await opened;
    await clone.waitForURL(origin + "/away");
    const length = await original.evaluate(() => history.length);
    assert(length >= 3);
    assert.equal(await clone.evaluate(() => history.length), length);
    const [first, last] = order === "original-only" ? [original, clone] : [clone, original];
    async function back(page) {
      await page.goBack();
      await verify(page, bytes);
      await page.reload();
      await verify(page, bytes);
    }
    const both = order === "original-first" || order === "clone-first";
    if (order === "original-first") await back(last);
    await back(first);
    if (order === "clone-first") await back(last);
    if (order === "reset") {
      await Promise.all([first.waitForEvent("load"), first.locator("#reset").click()]);
      await box(first).waitFor();
      await first.reload();
      await box(first).waitFor();
      assert.equal(await box(first).inputValue(), "");
      assert.equal(await first.locator(".recovery").count(), 0);
      assert(!await first.evaluate(scope => Object.keys(sessionStorage).some(k => k.startsWith("thread-draft:" + scope + ":")), scope));
    } else await dismiss(first);
    await first.close();
    if (both) await last.goto(origin + "/away");
    assert((await counts(last, true)).control);
    const collector = await ctx.newPage();
    await show(collector);
    assert(!(await counts(collector)).control, "Cleanup did not run");
    await collector.close();
    await back(last);
    if (crowded) assert(await last.evaluate(() => sessionStorage.other.length === 3 * 1024 * 1024));
    await dismiss(last);
    await last.reload();
    await box(last).waitFor();
    const left = await counts(last);
    assert.deepEqual(left, kept(1));
    console.log(ctx.browser().version(), order, length, "history entries, exact bytes,", left.count, "pictures", left.pins, "pins remain");
  } finally { await ctx.close(); }
}

engines(["chrome"]); // Only Chromium lets a worker duplicate a tab.
const { chromium } = playwright();
const orders = ["fresh", "clone-only", "original-only", "original-first", "clone-first", "reset",
  "address", "address-clone", "later", "live", "older-tab", "mixed", "mixed-back", "full", "full-new", "running", "running-two", "three", "cycles", "interrupted", "opened", "growth"];
// Optional filters let independent cases run in separate processes.
const rooms = ["normal", "crowded"], args = process.argv.slice(2);
const [wanted, room] = rooms.includes(args[0]) ? [undefined, ...args] : args;
if (args.length > (wanted ? 2 : 1) || (wanted && !orders.includes(wanted)) || (room && !rooms.includes(room))) {
  console.error("Usage: node tests/duplicate-picture.cjs [" + orders.join("|") + "] [" + rooms.join("|") + "]");
  process.exit(2);
}
const needsOlder = order => order.startsWith("mixed") && !older;
if (wanted && needsOlder(wanted)) {
  console.error("Set OLDER_DIST to a prepared preview of an earlier commit");
  process.exit(2);
}
(async () => {
  const left = [false, true].flatMap(crowded => orders.map(order => [crowded, order]))
    .filter(([crowded, order]) => (!wanted || order === wanted) && (!room || crowded === (room === "crowded")));
  // Each case has a browser of its own.
  await Promise.all(Array.from({ length: 2 }, async () => { while (left.length) await one(...left.shift()); }));
  if (!process.exitCode) require("./probe-result.cjs")(["duplicate-picture", ...args].join("-"), "chrome");
  async function one(crowded, order) {
    if (needsOlder(order)) return console.log("SKIPPED", crowded ? "crowded" : "normal", order, "without OLDER_DIST");
    const dir = mkdtempSync(path.join(require("node:os").tmpdir(), "hub-styr-duplicate-"));
    console.log(crowded ? "crowded" : "normal", order);
    try { await run(order, dir, crowded); }
    catch (error) {
      console.error(order, error.name, error.message.split("\n")[0], error.stack.split("\n").filter(line => line.includes("duplicate-picture.cjs:")).join("\n"));
      process.exitCode = 1;
    } finally { rmSync(dir, { recursive: true, force: true, maxRetries: 3 }); }
  }
})();
