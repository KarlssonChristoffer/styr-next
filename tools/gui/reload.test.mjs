// A saved change shows at once, and the reader keeps the open thread, the place in it, the draft and the cursor.
// Runs the same page as `node tools/gui.mjs`, on a copy of app/, and prints how long each kind of change takes to show.
// Needs a browser, Playwright on NODE_PATH and Rust: node --test tools/gui/reload.test.mjs
import assert from "node:assert/strict";
import { appendFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test, { after, before } from "node:test";
import { chrome } from "./browser.mjs";
import { gallery } from "./scenes.mjs";
import { build, packages } from "./servers.mjs";
import { copyWindow, serve } from "./window.mjs";

// Å and a space, since folders on a real computer have them.
const home = mkdtempSync(path.join(tmpdir(), "styr gui Å-"));
const KEY = "a".repeat(64);
const DRAFT = "Half a thought about the button";
let app, page, browser, examples, view, window;
const sockets = new Set();
/** How many times the window has started over. A look that changes must not cost that. */
let starts = 0;

before(async () => {
  await packages();
  const programs = await build();
  app = copyWindow(path.join(home, "copy"));
  mkdirSync(path.join(home, "data"));
  const actions = { list: () => ({ scenes: examples.list.map(({ id, name }) => ({ id, name })), branch: "test", light: false }), go: ({ scene }) => examples.go(scene), unplug: () => examples.unplug() };
  page = await serve({ app, wanted: 15_100, key: KEY, actions, cacheDir: path.join(home, "vite") });
  examples = gallery({ programs, home: path.join(home, "data"), origin: page.origin });
  await examples.open();
  browser = await chrome();
  view = await browser.newPage({ viewport: { width: 1200, height: 700 } });
  view.on("websocket", socket => {
    if (!socket.url().endsWith("/ws")) return;
    starts++;
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
  });
  await view.goto(`${page.origin}/gui#key=${KEY}&scene=tools`);
  await view.waitForFunction(() => document.body.dataset.shown === "tools");
  window = view.frames().find(f => f !== view.mainFrame());
});

after(async () => {
  await browser?.close();
  await Promise.all([examples?.close(), page?.page.close()]);
  rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
});

/** What the reader would miss. */
const now = () => window.evaluate(() => {
  const box = document.querySelector("textarea");
  const talk = [...document.querySelectorAll("main *")].find(el => el.scrollHeight > el.clientHeight + 40 && /auto|scroll/.test(getComputedStyle(el).overflowY) && el !== box);
  const list = [...document.querySelectorAll("nav *")].find(el => el.scrollHeight > el.clientHeight + 40 && /auto|scroll/.test(getComputedStyle(el).overflowY));
  return { title: document.querySelector("h1").textContent, draft: box.value, cursor: [box.selectionStart, box.selectionEnd, document.activeElement === box], talk: Math.round(talk.scrollTop), list: Math.round(list.scrollTop) };
});

const style = n => source => source.replace("</style>", `  :global(html) { --saved-${n}: yes; }\n</style>`);
const markup = n => source => source.replace(/\n<style>/, `\n<i hidden data-saved="${n}"></i>\n<style>`);
const cases = [
  ["a colour in app.css", "src/app.css", n => source => source.replace("--bg: #191919;", `--bg: #191919; --saved-${n}: yes;`)],
  ["the look of the conversation", "src/parts/Transcript.svelte", style],
  ["the look of the whole window", "src/App.svelte", style],
  ["the content of the conversation", "src/parts/Transcript.svelte", markup],
  ["the content of a thread", "src/parts/Thread.svelte", markup],
  ["the message box", "src/parts/Composer.svelte", markup],
  ["the thread list", "src/parts/List.svelte", markup],
  ["a reply", "src/parts/Reply.svelte", markup],
  ["the frame around everything", "src/App.svelte", markup, true],
  ["the words", "src/lib/words.ts", n => source => source + `\ndocument.documentElement.dataset.saved = "${n}";\n`, true],
];

for (const [i, [what, name, change, again]] of cases.entries()) {
  test(`${what} changes without losing the reader's place`, async t => {
    const box = window.locator("textarea");
    await box.fill(DRAFT);
    await box.evaluate(el => el.setSelectionRange(5, 9));
    await window.evaluate(() => {
      const scrolls = el => el.scrollHeight > el.clientHeight + 40 && /auto|scroll/.test(getComputedStyle(el).overflowY);
      const [talk, list] = ["main", "nav"].map(part => [...document.querySelectorAll(part + " *")].find(el => scrolls(el) && el.tagName !== "TEXTAREA"));
      talk.scrollTop = 0;
      talk.scrollTop = 230;
      list.scrollTop = 120;
    });
    // The window notes a scroll in the next frame.
    await window.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    const kept = await now();
    assert.ok(kept.talk > 100 && kept.list > 50, "The example is too short to scroll");
    const n = String(1000 + i);
    const startsBefore = starts;
    const file = path.join(app, name);
    const source = readFileSync(file, "utf8");
    const changed = change(n)(source);
    assert.notEqual(changed, source, "The test no longer changes this file");
    const began = performance.now();
    writeFileSync(file, changed);
    for (;;) {
      const shown = await window.evaluate(n => !!document.querySelector(`[data-saved="${n}"]`) || document.documentElement.dataset.saved === n || getComputedStyle(document.documentElement).getPropertyValue("--saved-" + n).trim() === "yes", n).catch(() => false);
      if (shown) break;
      assert.ok(performance.now() - began < 5000, "The change never showed");
    }
    t.diagnostic(`${Math.round(performance.now() - began)} ms from saved to visible`);
    // The place comes back with the thread, which a new page has to read first.
    let last;
    for (const end = performance.now() + 4000; performance.now() < end;) {
      last = await now().catch(() => undefined);
      if (JSON.stringify(last) === JSON.stringify(kept)) break;
    }
    assert.deepEqual(last, kept);
    await view.waitForTimeout(150);
    assert.deepEqual(await now(), kept, "It moved afterwards");
    assert.equal(sockets.size, 1, "The window must have one line to the server");
    assert.equal(starts - startsBefore, again ? 1 : 0, "How often the page started over");
  });
}

test("the page can be looked at in light and dark, also after a change", async () => {
  const file = path.join(app, "src/app.css");
  const source = readFileSync(file, "utf8");
  const shows = (colour, media) => window.waitForFunction(([colour, media]) =>
    getComputedStyle(document.body).backgroundColor === colour && matchMedia("(prefers-color-scheme: light)").matches === media, [colour, media], { timeout: 5000 });
  for (const light of ["rgb(250, 250, 240)", "rgb(240, 250, 250)"]) {
    writeFileSync(file, `${source}\n@media (prefers-color-scheme: light) and (width > 10px) { :root { --bg: ${light}; } }\n`);
    await view.getByRole("button", { name: "Light" }).click();
    await shows(light, true);
    await view.getByRole("button", { name: "Dark" }).click();
    await shows("rgb(25, 25, 25)", false);
  }
  writeFileSync(file, source.replace("--bg: #191919;", "--bg: light-dark(#fffffe, #191919);").replace("color-scheme: dark;", "color-scheme: light dark;"));
  await view.getByRole("button", { name: "Light" }).click();
  await shows("rgb(255, 255, 254)", true);
  await view.getByRole("button", { name: "Dark" }).click();
  await shows("rgb(25, 25, 25)", false);
  writeFileSync(file, source);
});

test("a mistake in a file is shown, and is gone when it is corrected", async () => {
  const file = path.join(app, "src/parts/Reply.svelte");
  const source = readFileSync(file, "utf8");
  appendFileSync(file, "\n{#if}\n");
  await window.locator("vite-error-overlay").waitFor({ state: "attached", timeout: 5000 });
  // Two saves within a few milliseconds count as one for the file watcher. Nobody is that quick.
  await view.waitForTimeout(300);
  writeFileSync(file, source);
  await window.locator("vite-error-overlay").waitFor({ state: "detached", timeout: 5000 });
  assert.equal(await window.locator("textarea").inputValue(), DRAFT);
});
