// Whatever the server says, and however the line breaks, the window shows every message once and in the server's order.
// This is about messages and replies once the window has settled, not steps, questions or how the text is formatted.
// Plays random news against a copy of the thread kept here and compares the rows after each burst. Opens no port.
//   node tests/message-order.test.cjs          # needs the built app and playwright-core on NODE_PATH
// ENGINE chooses one browser: chrome, webkit or firefox. SEED repeats a run and BURSTS makes it longer. APP_DIST picks another built window.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");

const engines = { firefox, chrome: chromium, webkit };
const only = process.env.ENGINE;
if (only !== undefined && !Object.hasOwn(engines, only)) {
  console.error("ENGINE must be chrome, webkit or firefox when set.");
  process.exit(2);
}
const SEEDS = process.env.SEED ? [Number(process.env.SEED)] : [1, 2, 3];
const BURSTS = Number(process.env.BURSTS || 60);
const dist = path.resolve(process.env.APP_DIST || "app/dist");
const bare = (s) => s.replace(/\s/g, "");

/** The same numbers each time for the same seed (mulberry32). */
const dice = (seed) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

async function run(browser, seed) {
  const random = dice(seed), below = (n) => Math.floor(random() * n);
  const now = Date.now();
  const thread = { id: "long", title: "Long thread", cwd: "/tmp/project", state: "working", activity: { phase: "writing", since: now }, created: now, updated: now };
  // The thread as the server has it.
  let items = [], rev = 0, id = 0, words = 0, socket;
  const text = (said, done) => ({ id: ++id, ts: now, kind: "text", text: said, done });
  const user = (said, status, uuid) => ({ id: ++id, ts: now, kind: "user", text: said, uuid, status, images: [] });
  for (let i = 0; i < 300; i++) items.push(i % 3 ? text(`Reply ${i} is done.`, true) : user(`Message ${i} here.`, "read", `old-${i}`));

  const counts = { item: 0, more: 0, moved: 0, dropped: 0, replaced: 0, lost: 0, reconnected: 0, read: 0 };
  const say = (news) => {
    rev++;
    // Now and then one goes missing on the way, so the window has to read the thread again.
    if (random() < 0.02) return void counts.lost++;
    socket?.send(JSON.stringify({ thread: "long", rev, ...news }));
  };
  const add = (item) => { items.push(item); say({ t: "item", item }); };
  const drop = (gone) => { items = items.filter((i) => i !== gone); say({ t: "drop", id: gone.id }); };
  const replace = (old, item) => { items = items.map((i) => (i === old ? item : i)); say({ t: "item", item }); };
  function step() {
    const growing = items.findLast((i) => i.kind === "text" && !i.done);
    const queued = items.filter((i) => i.kind === "user" && i.status === "queued");
    const what = below(20);
    if (what < 9) {
      if (!growing) return counts.item++, add(text(`Start ${id}`, false));
      const more = `${below(8) ? " " : "\n\n"}word${++words}`;
      items = items.map((i) => (i === growing ? { ...i, text: i.text + more } : i));
      counts.more++;
      return say({ t: "more", id: growing.id, text: more });
    }
    if (what < 11 && growing) return replace(growing, { ...growing, done: true });
    if (what < 13) return counts.item++, add(user(`Question ${id} waits.`, "queued", `sent-${id}`));
    // The agent reads a waiting message: it leaves its place and comes last, with a new number.
    if (what < 16 && queued.length) {
      const [first] = queued;
      counts.moved++;
      drop(first);
      return add(user(first.text, "read", first.uuid));
    }
    if (what === 16 && queued.length) return counts.dropped++, drop(queued[below(queued.length)]);
    if (what === 17) {
      const done = items.filter((i) => i.kind === "text" && i.done), old = done[below(done.length)];
      return counts.replaced++, replace(old, { ...old, text: `${old.text} Corrected${++words}.` });
    }
    if (what === 18) return say({ t: "thread", data: { ...thread, updated: now + rev } });
    counts.item++;
    return add(text(`Whole ${id} at once.`, true));
  }
  /** Every message once, in the server's order, with those the agent has not read last. */
  const expected = () => {
    const waits = (i) => i.kind === "user" && i.status === "queued";
    return [...items.filter((i) => !waits(i)), ...items.filter(waits)].map((i) => `${i.id} ${bare(i.text)}`);
  };

  const page = await browser.newPage();
  try {
    page.setDefaultTimeout(8000);
    const errors = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await page.routeWebSocket("**/ws", (ws) => {
      ws.onMessage(() => { socket = ws; ws.send(JSON.stringify({ t: "hello" })); });
    });
    await page.route("**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== "http://127.0.0.1:1430") return route.abort();
      if (url.pathname === "/api/state") return route.fulfill({ json: { folders: [], threads: [thread], decision_ids: 1, claude: true, limit: null } });
      if (url.pathname === "/api/threads/long") {
        counts.read++;
        const body = JSON.stringify({ rev, items });
        // News goes on while the answer is on its way.
        await new Promise((ok) => setTimeout(ok, 30));
        return route.fulfill({ contentType: "application/json", body }).catch(() => {});
      }
      if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
      return route.fulfill({ path: path.join(dist, url.pathname === "/" ? "index.html" : url.pathname) });
    });
    await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
    await page.locator("button.thread").filter({ hasText: "Long thread" }).click();
    const rows = page.locator("main .view .row[data-key]");
    await rows.first().waitFor();
    if (seed % 2) while (await page.getByRole("button", { name: "Show earlier messages" }).count()) await page.getByRole("button", { name: "Show earlier messages" }).click();
    await page.keyboard.press("Control+End");
    const shown = () => rows.evaluateAll((all) => all.map((r) => `${r.dataset.key} ${(r.querySelector(".reply") ?? r.querySelector(".mine p, p"))?.textContent.replace(/\s/g, "")}`));
    const settled = async (when) => {
      const end = Date.now() + 8000;
      for (;;) {
        const seen = await shown(), want = expected();
        // The oldest rows can be left out, but never one among those shown.
        try {
          assert(seen.length >= Math.min(120, want.length), `only ${seen.length} rows`);
          return assert.deepEqual(seen, want.slice(-seen.length));
        } catch (e) {
          if (Date.now() > end) throw new Error(`seed ${seed}, ${when}: ${e.message}`);
        }
        await new Promise((ok) => setTimeout(ok, 20));
      }
    };
    await settled("at the start");
    for (let burst = 0; burst < BURSTS; burst++) {
      for (let i = 0, n = 1 + below(15); i < n; i++) {
        step();
        if (!below(4)) await new Promise((ok) => setTimeout(ok, below(20)));
      }
      if (!below(8)) {
        counts.reconnected++;
        const old = socket;
        socket = undefined;
        await old.close();
        for (let i = below(6); i > 0; i--) step();
        // A server that starts again counts from the beginning.
        if (below(2)) rev = below(3);
        const end = Date.now() + 8000;
        while (!socket) {
          assert(Date.now() < end, "the window never came back");
          await new Promise((ok) => setTimeout(ok, 10));
        }
      }
      // News after a lost one is what tells the window that something is missing.
      rev++;
      socket.send(JSON.stringify({ t: "thread", thread: "long", rev, data: { ...thread, updated: now + rev } }));
      await settled(`after burst ${burst}`);
    }
    assert.deepEqual(errors, []);
    return counts;
  } finally {
    await page.close();
  }
}

(async () => {
  for (const [name, engine] of Object.entries(engines).filter(([name]) => !only || name === only)) {
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      for (const [i, counts] of (await Promise.all(SEEDS.map((seed) => run(browser, seed)))).entries()) {
        console.log(name, "seed", SEEDS[i], JSON.stringify(counts));
        // A run that never came to a case says nothing about it.
        if (BURSTS >= 60) for (const [what, n] of Object.entries(counts)) assert(n > 0, `${what} never happened`);
      }
    } finally {
      await browser.close();
    }
    require("./probe-result.cjs")("message-order", name);
  }
})().catch((e) => {
  console.error(e.stack);
  process.exitCode = 1;
});
