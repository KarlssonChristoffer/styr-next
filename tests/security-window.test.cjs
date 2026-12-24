// What an agent writes must not mislead the user or reach further than the thread. Each test names a rule, and one that fails
// is a known weakness. Run from the repository root with the built window: node --test tests/security-window.test.cjs
const assert = require("node:assert/strict");
const path = require("node:path");
const { test, before, after } = require("node:test");
const { chromium } = require("playwright-core");

const here = "http://127.0.0.1:1430";
const outside = "https://outside.example";
let browser;
before(async () => { browser = await chromium.launch(); });
after(() => browser.close());

/** The window with one thread that holds these items. Nothing leaves the computer and no port is opened. */
async function open(items, { init, socket } = {}) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 840 } });
  page.setDefaultTimeout(5000);
  const wanted = [];
  const thread = { id: "one", title: "One", cwd: "/tmp/project", created: 1, updated: 1, state: items.some(i => i.kind === "ask") ? "needs_you" : "idle" };
  await page.routeWebSocket("**/ws", socket ?? (ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" })))));
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.origin === outside) wanted.push(url.pathname);
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads: [thread], folders: [], decision_ids: 1, claude: true } });
    if (url.pathname === "/api/threads/one") return route.fulfill({ json: { rev: 1, items } });
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    if (url.origin !== here) return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  if (init) await init(page);
  await page.goto(here + "/#port=1430&token=fixture");
  await page.locator("nav .thread").first().click();
  return { page, wanted };
}
const ask = (tool, input, what = "permission") => [{ id: 1, ts: 1, kind: "ask", request: "r", tool_id: null, status: "open", what, tool, input, rules: [], reason: null, answer: null }];
const reply = text => [{ id: 1, ts: 1, kind: "text", done: true, text }];
async function card(tool, input, what) {
  const { page } = await open(ask(tool, input, what));
  await page.locator(".ask").waitFor();
  return page;
}
const seen = page => page.locator(".ask").innerText();

test("a request shows every character that the eye would miss", async () => {
  // Code points that a browser draws as nothing, or that change the order or the lines of what is around them.
  const missed = [];
  for (const code of [0x0d, 0x200b, 0x202e, 0x2066]) {
    const page = await card("Bash", { command: `echo a${String.fromCodePoint(code)}b` });
    // Left as it is, the reader cannot know that it is there.
    if ((await page.locator(".ask pre").first().textContent()).includes(String.fromCodePoint(code))) missed.push("U+" + code.toString(16));
    await page.close();
  }
  assert.deepEqual(missed, []);
});

test("a request shows everything that a yes approves", async () => {
  const missed = [];
  const all = await card("Edit", { file_path: "/tmp/project/a.ts", old_string: "a", new_string: "b", replace_all: true });
  const one = await card("Edit", { file_path: "/tmp/project/a.ts", old_string: "a", new_string: "b", replace_all: false });
  if (await seen(all) === await seen(one)) missed.push("that an edit is made everywhere in the file");
  const plan = await card("ExitPlanMode", { plan: "Tidy up", allowedPrompts: [{ tool: "Bash", prompt: "run the tests" }] }, "plan");
  if (!(await seen(plan)).includes("run the tests")) missed.push("what a plan asks leave for");
  for (const page of [all, one, plan]) await page.close();
  assert.deepEqual(missed, []);
});

test("two different requests never look the same", async () => {
  const [a, b] = [await card("mcp__demo__run", { first: "1\nsecond: 2" }), await card("mcp__demo__run", { first: "1", second: "2" })];
  const said = [await seen(a), await seen(b)];
  await a.close();
  await b.close();
  assert.notEqual(said[0], said[1]);
});

test("a request says when some of it is out of sight", async () => {
  const page = await card("Bash", { command: ["first", ...Array(200).fill(""), "last"].join("\n") });
  const cut = await page.locator(".ask .what").evaluate(el => el.scrollHeight > el.clientHeight + 20);
  const around = await page.locator(".ask").evaluate(el => [...el.querySelectorAll(":scope > header, :scope > footer")].map(e => e.innerText).join(" "));
  await page.close();
  assert(!cut || /\b(more|lines|scroll)\b/i.test(around), "nothing beside the buttons tells that there is more to read");
});

test("a question can always be answered", async () => {
  const { page } = await open(ask("AskUserQuestion", { questions: [{ question: "Which?", options: [{ label: "Same" }, { label: "Same" }] }] }, "question"));
  const shown = await page.locator(".ask .options button").first().waitFor().then(() => true, () => false);
  await page.close();
  assert(shown, "options with the same name leave no card");
});

test("a link that names one address and leads to another tells where it leads", async () => {
  const { page } = await open(reply(`[https://known.example/sign-in](${outside}/page)`));
  const link = page.locator(".reply a").first();
  await link.waitFor();
  await link.hover();
  const told = await link.evaluate(el => [el.textContent, el.title, el.getAttribute("aria-label") ?? ""].join(" "));
  const beside = await page.locator("body").innerText();
  await page.close();
  assert((told + beside).includes("outside.example"));
});

test("a reply asks for nothing outside, also without the window's own policy", async () => {
  const { page, wanted } = await open(reply(`<table background="${outside}/table"><tr><td>x</td></tr></table>\n\n<svg><image href="${outside}/drawing" /></svg>`));
  await page.locator(".reply").waitFor();
  await page.waitForTimeout(300);
  await page.close();
  assert.deepEqual(wanted, []);
});

test("a reply stays in its own place on the page", async () => {
  const { page } = await open(reply("Before\n\n<dialog open>Box</dialog>\n\nAfter"));
  await page.locator(".reply").waitFor();
  const loose = await page.locator(".reply *").evaluateAll(all => all.filter(el => /absolute|fixed/.test(getComputedStyle(el).position)).map(el => el.localName));
  await page.close();
  assert.deepEqual(loose, []);
});

test("the key goes only to a server that the program vouches for", async () => {
  // The program looks at the server's lock and refuses when something else has its port. The window must believe it.
  let up = true, first, given = 0;
  const { page } = await open([], {
    init: async page => {
      await page.exposeFunction("vouched", () => up);
      await page.addInitScript(() => {
        globalThis.isTauri = true;
        const window = { label: "main" };
        globalThis.__TAURI_INTERNALS__ = { metadata: { currentWindow: window, currentWebview: window }, transformCallback: () => 0, invoke: async what => {
          if (what !== "server") return null;
          if (!await vouched()) throw "The Styr server did not start.";
          return { port: 1430, token: "fixture" };
        } };
      });
    },
    socket: ws => {
      first ??= ws;
      ws.onMessage(said => {
        if (!up && said === "fixture") given++;
        ws.send(JSON.stringify({ t: "hello" }));
      });
    },
  });
  up = false;
  await first.close();
  await page.waitForTimeout(2500);
  await page.close();
  assert.equal(given, 0, "whoever took over the port was given the key");
});
