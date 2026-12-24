// Two older images that load late must not move the message being read, however the reader got there.
// Uses the built window with intercepted HTTP and WebSocket traffic: no server, agent or listener.
// Run every engine, or name one: node tests/reading-jump.test.cjs chrome
// Thread switch regression only: node tests/reading-jump.test.cjs firefox --switch
// Returning to a thread with pictures at or below the reading row, or while it loads: add --return instead.
// Leaving a thread before the browser reports the scroll away from its end: add --leave instead.
const assert = require("node:assert/strict");
const path = require("node:path");
const zlib = require("node:zlib");
const { chromium, firefox, webkit } = require("playwright-core");

const ROWS = 140; // The window first shows the last 120.
const LIMIT = 3; // Pixels the message being read may move.
const SIZES = { narrow: { width: 760, height: 840 }, wide: { width: 1600, height: 840 } }; // 760 is the window's minimum.
// Late: the images are among the 20 hidden rows and wait for the test. Loaded: shown from the start and decoded first.
const IMAGES = { late: [8, 10], loaded: [24, 26], edge: [100], below: [139], loading: [] };
const WORD = "harbour"; // Found once, six rows below the second image.

function png(width, height) {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]), size = Buffer.alloc(4), sum = Buffer.alloc(4);
    size.writeUInt32BE(data.length);
    sum.writeUInt32BE(zlib.crc32(body));
    return Buffer.concat([size, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width);
  head.writeUInt32BE(height, 4);
  head[8] = 8; // Eight bits of grey.
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head),
    chunk("IDAT", zlib.deflateSync(Buffer.alloc((width + 1) * height))), chunk("IEND", Buffer.alloc(0))]);
}
const picture = png(1600, 640);

async function check(browser, size, way, kind) {
  const page = await browser.newPage({ viewport: SIZES[size] });
  try {
    page.setDefaultTimeout(5000);
    const errors = [];
    page.on("pageerror", e => errors.push(e.name));
    const keys = IMAGES[kind], match = keys[1] + 6;
    const asked = new Set(), release = {};
    const gates = Object.fromEntries(keys.map(key => [key, new Promise(ok => { release[key] = ok; })]));
    if (kind !== "late") for (const key of keys) release[key]();
    const thread = { id: "long", title: "Long thread", cwd: "/tmp/project", state: "idle", created: 1, updated: 1 };
    const threads = [thread];
    if (["switch", "return", "leave"].includes(way)) threads.push({ ...thread, id: "other", title: "Other thread" });
    const items = Array.from({ length: ROWS }, (_, i) => {
      const id = i + 1;
      if (keys.includes(id)) return { id, ts: 1, kind: "user", uuid: "sent-" + id, text: "Picture " + id, images: [id], status: "read" };
      return { id, ts: 1, kind: "text", done: true, text: `Reply ${id}${id === match ? " " + WORD : ""}\n\n- one\n- two` };
    });
    let socket, history = Promise.resolve();
    await page.routeWebSocket("**/ws", ws => { socket = ws; ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))); });
    await page.route("**/*", async route => {
      const url = new URL(route.request().url());
      if (url.protocol === "blob:") return route.continue();
      if (url.pathname === "/api/search") return route.fulfill({ json: { long: `Reply ${match} ${WORD}` } });
      if (url.pathname === "/api/state") return route.fulfill({ json: { folders: [], threads, decision_ids: 1, claude: true, limit: null } });
      if (url.pathname === "/api/threads/other") {
        const replies = items.slice(-60).map(item => ({ ...item, id: item.id + 1000 }));
        return route.fulfill({ json: { rev: 0, items: replies } });
      }
      if (url.pathname === "/api/threads/long") await history;
      if (url.pathname === "/api/threads/long") return route.fulfill({ json: { rev: 0, items } });
      if (url.pathname.startsWith("/api/images/")) {
        const key = Number(url.pathname.split("/").pop());
        asked.add(key);
        await gates[key];
        return route.fulfill({ contentType: "image/png", body: picture }).catch(() => {});
      }
      if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
      if (url.origin !== "http://127.0.0.1:1430") return route.abort();
      return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
    });

    const view = page.locator("main .view");
    const row = key => view.locator(`[data-key="${key}"]`);
    /** Waits until neither the place nor the height has changed for ten frames. */
    const settled = () => view.evaluate(el => new Promise((done, reject) => {
      const limit = performance.now() + 5000;
      let last = "", same = 0;
      requestAnimationFrame(function look() {
        if (performance.now() > limit) return reject(new Error("Scrolling did not settle"));
        const now = el.scrollTop + " " + el.scrollHeight;
        same = now === last ? same + 1 : 0;
        last = now;
        if (same === 10) done(); else requestAnimationFrame(look);
      });
    }));
    const decoded = key => page.waitForFunction(async key => {
      const img = document.querySelector(`main .view [data-key="${key}"] img`);
      if (!img?.complete || !img.naturalWidth) return false;
      await img.decode();
      return img.getBoundingClientRect().height > 24;
    }, key);
    /** The first whole reply on the screen, and how far below the view's top it is. */
    const reading = () => view.evaluate(el => {
      const area = el.getBoundingClientRect();
      const found = [...el.querySelectorAll(".row.answer")].find(r => {
        const box = r.getBoundingClientRect();
        return box.top >= area.top && box.bottom <= area.bottom;
      });
      return { key: found.dataset.key, top: found.getBoundingClientRect().top - area.top };
    });
    const topOf = key => row(key).evaluate(el => el.getBoundingClientRect().top - el.closest(".view").getBoundingClientRect().top);
    const wheel = async pixels => {
      const box = await view.boundingBox();
      await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
      const from = await view.evaluate(el => el.scrollTop);
      await page.mouse.wheel(0, pixels);
      await page.waitForFunction(from => document.querySelector("main .view").scrollTop !== from, from);
      await settled();
      return await view.evaluate(el => el.scrollTop) - from;
    };

    await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
    // A search typed before the window has its threads finds nothing, so wait for the list either way.
    const listed = page.locator("nav button.thread").filter({ hasText: "Long thread" });
    await listed.waitFor();
    if (way !== "search" || kind === "loaded") {
      await listed.click();
      await row(ROWS).waitFor();
      await page.evaluate(() => document.fonts.ready);
      if (kind === "loaded") for (const key of keys) await decoded(key);
      await settled();
    }
    if (way === "return") {
      const other = page.locator("nav button.thread").filter({ hasText: "Other thread" });
      const bottom = () => view.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
      for (const key of keys) await decoded(key);
      await settled();
      // Edge: the top of the view cuts through a picture. Below: a picture follows the reader near the end.
      await wheel(kind === "edge" ? await topOf(keys[0]) + 180 : -120);
      const here = await reading();
      assert(await bottom() > 48, "the reader has left the end");
      if (kind === "edge") assert(await topOf(keys[0]) < 0 && +here.key === keys[0] + 1, "the picture crosses the top edge");
      await other.click();
      await row(1000 + ROWS).waitFor();
      await settled();
      if (kind === "loading") {
        // A reconnect drops the history of threads that are not open. Hold the next read of it.
        let arrive;
        history = new Promise(ok => { arrive = ok; });
        const reloaded = page.waitForResponse("**/api/state");
        await socket.close();
        await reloaded;
        await listed.click();
        await view.locator(".loading").waitFor();
        await page.keyboard.press("Control+End");
        arrive();
      } else await listed.click();
      await row(ROWS).waitFor();
      for (const key of keys) await decoded(key);
      await settled();
      if (kind === "loading") {
        assert(await bottom() < 2, `Ctrl+End while the thread loads must follow the end, stopped ${await bottom()} px above it`);
      } else {
        const moved = +(await topOf(here.key) - here.top).toFixed(2);
        assert(Math.abs(moved) <= LIMIT, `returning moved reply ${here.key} ${moved} px`);
      }
      if (kind === "below") {
        // Look in and leave again while the picture is missing. The thread is shorter then, so the reply sits too low.
        const key = keys[0];
        const hold = () => { asked.clear(); gates[key] = new Promise(ok => { release[key] = ok; }); };
        await other.click();
        await row(1000 + ROWS).waitFor();
        await settled();
        hold();
        await listed.click();
        await row(ROWS).waitFor();
        await settled();
        assert(asked.has(key), "picture is pending on the short visit");
        assert(await topOf(here.key) - here.top > LIMIT, "the missing picture moves the reply");
        await other.click();
        await row(1000 + ROWS).waitFor();
        await settled();
        await listed.click();
        await row(ROWS).waitFor();
        release[key]();
        await decoded(key);
        await settled();
        const shifted = +(await topOf(here.key) - here.top).toFixed(2);
        assert(Math.abs(shifted) <= LIMIT, `leaving while a picture was missing moved reply ${here.key} ${shifted} px`);
        // This time move away from the restored position before the image returns.
        await other.click();
        await row(1000 + ROWS).waitFor();
        await settled();
        hold();
        await listed.click();
        await row(ROWS).waitFor();
        await settled();
        assert(asked.has(key), "picture is pending on return");
        await wheel(-400);
        const chosen = await reading();
        release[key]();
        await decoded(key);
        await settled();
        assert(Math.abs(await topOf(chosen.key) - chosen.top) <= LIMIT, "a late picture undid manual scrolling");
        await page.keyboard.press("Control+End");
        await settled();
        assert(await bottom() < 2, "Ctrl+End must resume following");
      }
      assert.deepEqual(errors, []);
      return [];
    }
    if (way === "leave") {
      const bottom = () => view.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
      assert(await bottom() < 2, "the thread opens at its end");
      // Page Up moves the view at once, but its scroll event waits for the next frame. Switching in
      // the same key press always comes first, like a click that beats that frame.
      await page.evaluate(() => {
        const view = document.querySelector("main .view");
        const other = [...document.querySelectorAll("nav button.thread")].find(el => el.textContent.includes("Other thread"));
        let events = 0;
        view.addEventListener("scroll", () => events++);
        window.addEventListener("keydown", () => {
          window.left = { bottom: view.scrollHeight - view.scrollTop - view.clientHeight, events };
          other.click();
        }, { once: true });
      });
      await page.keyboard.press("PageUp");
      await row(1000 + ROWS).waitFor();
      const left = await page.evaluate(() => window.left);
      assert(left.bottom > 48, "the reader has left the end");
      assert.equal(left.events, 0, "the thread changes before the scroll event");
      await settled();
      await listed.click();
      await row(ROWS).waitFor();
      await settled();
      const back = await bottom();
      assert(Math.abs(back - left.bottom) <= LIMIT, `left ${left.bottom} px above the end, returned ${back} px above it`);
      assert.deepEqual(errors, []);
      return [];
    }
    if (way !== "search") {
      const button = view.getByRole("button", { name: "Show earlier messages" });
      await button.focus();
      await page.keyboard.press("Control+Home");
      // Start below the images when they are already loaded.
      if (kind === "loaded") await view.evaluate((el, key) => { el.scrollTop += el.querySelector(`[data-key="${key}"]`).getBoundingClientRect().top - el.getBoundingClientRect().top - 24; }, match);
      await settled();
      const before = await reading();
      await button.evaluate(el => el.focus({ preventScroll: true }));
      await page.keyboard.press("Enter");
      await row(1).waitFor();
      await settled();
      assert(Math.abs(await topOf(before.key) - before.top) < 2, "showing earlier messages keeps the place before any image loads");
    } else {
      const search = page.getByLabel("Search threads");
      await search.fill(WORD);
      await page.locator("nav button.thread").filter({ hasText: WORD }).waitFor();
      await search.press("Enter");
      await row(match).waitFor();
      await page.evaluate(() => document.fonts.ready);
      await settled();
      const top = await topOf(match), height = await view.evaluate(el => el.clientHeight);
      assert(top > 0 && top < height, "search shows the matching reply");
    }
    const middle = await view.evaluate(el => [el.scrollTop, el.scrollHeight - el.scrollTop - el.clientHeight]);
    assert(middle.every(space => space > 48), "the reader is in the middle of the history");

    const moves = [];
    const measure = async (when, key, act) => {
      assert(await row(key).evaluate(el => el.getBoundingClientRect().bottom <= el.closest(".view").getBoundingClientRect().top), "the image is above the screen");
      const height = () => row(key).evaluate(el => el.getBoundingClientRect().height);
      const place = await reading(), was = await height();
      await act();
      await decoded(key);
      await settled();
      moves.push({ when, reply: +place.key, moved: +(await topOf(place.key) - place.top).toFixed(2), grew: +(await height() - was).toFixed(2) });
    };
    if (kind === "late") {
      for (let i = 0; i < 100 && asked.size < 2; i++) await page.waitForTimeout(20);
      assert.deepEqual([...asked].sort((a, b) => a - b), keys, "both images are on their way");
      for (const key of keys) assert.equal(await row(key).locator("img").evaluateAll(all => all.some(img => img.naturalWidth)), false, "no image has arrived yet");
    }
    if (way === "switch") {
      // Leave the expanded history while both pictures are still pending.
      await wheel(240);
      const here = await reading();
      const other = page.locator("nav button.thread").filter({ hasText: "Other thread" });
      await other.click();
      await row(1000 + ROWS).waitFor();
      await settled();
      await wheel(-480);
      const there = await reading();
      for (const key of keys) release[key]();
      await settled();
      assert(Math.abs(await topOf(there.key) - there.top) <= LIMIT, "late pictures moved the other thread");
      const verify = async (target, expected, last) => {
        await target.click();
        await row(last).waitFor();
        if (target === listed) for (const key of keys) await decoded(key);
        await settled();
        const back = await reading();
        console.log(size, "reply", expected.key, "returned to", back.key, "delta", +(back.top-expected.top).toFixed(2));
        assert.equal(back.key, expected.key, "returning changed the first whole reply");
        assert(Math.abs(back.top - expected.top) <= LIMIT, "returning moved the reply being read");
      };
      // Repeat to expose accumulated rounding when images load again.
      for (let visit = 0; visit < 5; visit++) {
        await verify(listed, here, ROWS);
        await verify(other, there, 1000 + ROWS);
      }
      await listed.click();
      for (const key of keys) await decoded(key);
      await settled();
      await page.keyboard.press("Control+End");
      await settled();
      await verify(other, there, 1000 + ROWS);
      await listed.click();
      await row(ROWS).waitFor();
      await settled();
      assert(await view.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight < 2), "returning follows the end");
      assert.deepEqual(errors, []);
      return moves;
    }
    if (way === "end") {
      await page.keyboard.press("Control+End");
      await settled();
      const bottom = () => view.evaluate(el => el.scrollHeight - el.scrollTop - el.clientHeight);
      assert(Math.abs(await bottom()) < LIMIT);
      for (const key of keys) {
        release[key]();
        await decoded(key);
        await settled();
        assert(Math.abs(await bottom()) < LIMIT, "late images must not interrupt following the end");
      }
      assert.deepEqual(errors, []);
      return moves;
    }
    await measure("first image", keys[0], () => release[keys[0]]());
    // The reader's own scroll is the new place to keep. Nothing may return to where the button or search left them.
    const wheeled = await wheel(240);
    assert(Math.abs(wheeled - 240) <= LIMIT, `the reader's own scroll moved ${wheeled} px`);
    await measure("second image, after scrolling", keys[1], () => release[keys[1]]());
    // With both in place, a scroll the other way stays too.
    const back = await wheel(-120);
    assert(Math.abs(back + 120) <= LIMIT, `the reader's own scroll back moved ${back} px`);
    assert.deepEqual(errors, []);
    return moves;
  } finally { await page.close(); }
}

(async () => {
  const args = process.argv.slice(2);
  const switching = args.at(-1) === "--switch", returning = args.at(-1) === "--return", leaving = args.at(-1) === "--leave";
  if (switching || returning || leaving) args.pop();
  assert(args.length <= 1, "expected [engine] [--switch | --return | --leave]");
  const only = args[0];
  const engines = Object.entries({ firefox, chrome: chromium, webkit }).filter(([name]) => !only || name === only);
  assert(engines.length, "unknown engine");
  for (const [name, engine] of engines) {
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    const jumps = [];
    try {
      console.log(name, browser.version());
      if (returning) {
        const failed = [];
        for (const kind of ["edge", "below", "loading"]) for (const size of Object.keys(SIZES)) {
          await check(browser, size, "return", kind).then(() => console.log("  ok", kind, size), e => {
            console.log("  failed", kind, size + ":", e.message.split("\n")[0]);
            failed.push(kind + " " + size);
          });
        }
        assert.deepEqual(failed, [], `${name}: returning to a thread lost the reader's place`);
        require("./probe-result.cjs")("reading-jump-return", name);
        continue;
      }
      if (leaving) {
        for (const size of Object.keys(SIZES)) await check(browser, size, "leave", "loading");
        require("./probe-result.cjs")("reading-jump-leave", name);
        continue;
      }
      if (switching) {
        for (const size of Object.keys(SIZES)) await check(browser, size, "switch", "late");
        require("./probe-result.cjs")("reading-jump-switch", name);
        continue;
      }
      for (const kind of ["loaded", "late"]) for (const way of kind === "late" ? ["older", "search", "end"] : ["older", "search"]) for (const size of ["narrow", "wide"]) {
        for (const m of await check(browser, size, way, kind)) {
          const line = `${kind} ${way} ${size}, ${m.when}: reply ${m.reply} moved ${m.moved} px (image row grew ${m.grew} px)`;
          console.log(" ", line);
          if (Math.abs(m.moved) > LIMIT) jumps.push(line);
        }
      }
    } finally { await browser.close(); }
    assert.deepEqual(jumps, [], `${name}: images loading above the reader moved the message being read more than ${LIMIT} px`);
    require("./probe-result.cjs")("reading-jump", name);
  }
})().catch(e => { console.error(e); process.exitCode = 1; });
