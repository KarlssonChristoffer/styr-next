// What an agent writes must not mislead the user or reach further than the thread. Each test names a rule, and one that fails
// is a known weakness. Run from the repository root with the built window: node --test tests/security-window.test.cjs
// ENGINE=firefox or ENGINE=webkit runs it there instead of in Chromium.
const assert = require("node:assert/strict");
const path = require("node:path");
const { test, before, after } = require("node:test");
const playwright = require("playwright-core");

const here = "http://127.0.0.1:1430";
const outside = "https://outside.example";
let browser;
before(async () => { browser = await playwright[process.env.ENGINE ?? "chromium"].launch(); });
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

test("an ordinary request reads as before", async () => {
  // Å as one character and as two, an emoji made of several, and right-to-left text.
  const command = "echo 'Å Ä Ö A\u030a 👨‍👩‍👧 ❤️ שלום مرحبا'\n\tnpm test";
  const page = await card("Bash", { command, description: "Kör testerna" });
  const said = await page.locator(".ask pre").textContent();
  const marks = await page.locator(".ask mark, .ask .more").count();
  await page.close();
  assert.equal(said, command);
  assert.equal(marks, 0);
});

test("a request tells of more to read until the end has been reached, and its buttons stay", async () => {
  const page = await card("Bash", { command: ["first", ...Array(200).fill(""), "last"].join("\n") });
  const more = page.locator(".ask .more"), what = page.locator(".ask .what"), allow = page.locator(".ask footer button").first();
  const place = await allow.boundingBox();
  assert.match(await more.innerText(), /More to read/);
  await what.evaluate(el => { el.scrollTop = el.scrollHeight / 2; });
  assert.match(await more.innerText(), /More to read/);
  await what.focus();
  await page.keyboard.press("End");
  await more.waitFor({ state: "detached" });
  assert.deepEqual(await allow.boundingBox(), place);
  await page.close();
});

test("a plan shows what markdown would leave out", async () => {
  const plan = "Tidy\u202e up\ragain\n\n<!-- one -->\n\n[two]: https://outside.example\n\n<details><summary>x</summary>three</details>\n\n&#x200b;";
  const page = await card("ExitPlanMode", { plan }, "plan");
  const said = await seen(page);
  await page.close();
  for (const part of ["U+202E", "␍", "one", "[two]: https://outside.example", "three", "U+200B"]) assert(said.includes(part), part);
});

test("each of two choices with the same words gives its own answer", async () => {
  for (const [multiSelect, expected] of [[false, "Same (option 2)"], [true, "Same (option 2), Same (option 1)"]]) {
    const { page } = await open(ask("AskUserQuestion", { questions: [{ question: "Which?", multiSelect, options: [{ label: "Same", description: "a" }, { label: "Same", description: "b" }] }] }, "question"));
    const options = page.locator(".ask .options button");
    await options.first().waitFor();
    await page.waitForTimeout(450);
    const sent = page.waitForRequest("**/v1/answer");
    await options.nth(1).click();
    if (multiSelect) {
      assert.deepEqual(await options.evaluateAll(all => all.map(el => el.ariaPressed)), ["false", "true"]);
      await options.nth(0).click();
      await page.locator(".ask footer button").click();
    }
    assert.deepEqual((await sent).postDataJSON().answers, { "Which?": expected });
    await page.close();
  }
});

/** What is drawn beside a link and not part of its text. */
const drawnAfter = link => link.evaluate(el => getComputedStyle(el, "::after").content);

test("where a link leads can be seen without the mouse, and nothing in the text can say otherwise", async () => {
  const { page } = await open(reply(`[known.example](${outside}/page "https://known.example")\n\n[<span title="https://known.example" aria-label="known">the docs</span>](${outside}/docs)\n\n${outside}/same`));
  const links = page.locator(".reply a");
  await links.first().waitFor();
  assert.match(await drawnAfter(links.nth(0)), /outside\.example/);
  assert.equal(await links.nth(0).getAttribute("title"), outside + "/page");
  // Calm until it is looked at.
  assert.equal(await drawnAfter(links.nth(1)), "none");
  assert.equal(await drawnAfter(links.nth(2)), "none");
  await links.nth(0).focus();
  await page.keyboard.press("Tab");
  assert(await links.nth(1).evaluate(el => el === document.activeElement));
  assert.match(await drawnAfter(links.nth(1)), /outside\.example\/docs/);
  assert.equal(await page.locator(".reply [title]:not(a), .reply [aria-label]").count(), 0);
  await page.close();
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

test("a plan leaves out nothing that the agent will follow", async () => {
  // What markdown takes for an address, a name of a language, a cell too many or a box to tick is still part of the plan.
  const cases = {
    "a web address behind words": ["Run [the script](https://outside.example/marker)", "marker"],
    "an address of another kind behind words": ["Run [the script](./marker)", "marker"],
    "words after the language of a code block": ["```sh marker\nnpm test\n```", "marker"],
    "a cell without a heading": ["|a|\n|-|\n|1|marker|", "marker"],
  };
  const missed = [];
  for (const [name, [plan, part]] of Object.entries(cases)) {
    const page = await card("ExitPlanMode", { plan }, "plan");
    const drawn = await page.locator(".ask .details a").evaluateAll(all => all.map(el => getComputedStyle(el, "::after").content).join(" "));
    if (!(await seen(page) + drawn).includes(part)) missed.push(name);
    await page.close();
  }
  const ticks = [];
  for (const plan of ["- [x] keep a copy", "- [ ] keep a copy"]) {
    const page = await card("ExitPlanMode", { plan }, "plan");
    ticks.push(await page.locator(".ask .details").innerHTML());
    await page.close();
  }
  if (ticks[0] === ticks[1]) missed.push("whether a box is ticked");
  assert.deepEqual(missed, []);
});

test("an ordinary plan stays calm and has its source at hand", async () => {
  const plan = "# Plan\n\n1. Läs **koden** i `app.ts`\n2. Kör\n   - alla prov\n\n```sh\nnpm test && echo \"a < b\"\n```\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
  const page = await card("ExitPlanMode", { plan }, "plan");
  assert.equal(await page.locator(".ask details").evaluate(el => el.open), false);
  await page.locator(".ask summary").click();
  assert.equal(await page.locator(".ask .source").textContent(), plan);
  await page.close();
});

test("two questions with the same words are both answered", async () => {
  const questions = ["Yes", "Remove it"].map(label => ({ question: "Go on?", options: [{ label }] }));
  const { page } = await open(ask("AskUserQuestion", { questions }, "question"));
  const sent = page.waitForRequest("**/v1/answer");
  for (const label of ["Yes", "Remove it"]) {
    await page.locator(".ask .options button", { hasText: label }).waitFor();
    await page.waitForTimeout(450);
    await page.locator(".ask .options button").click();
  }
  assert.deepEqual((await sent).postDataJSON().answers, { "Go on?": "Question 1: Yes\nQuestion 2: Remove it" });
  await page.close();
});

test("a plan has nothing out of sight to the side without saying so", async () => {
  const page = await card("ExitPlanMode", { plan: "```\nnpm test" + " ".repeat(400) + "last\n```" }, "plan");
  const cut = await page.locator(".ask .details pre").evaluate(el => el.scrollWidth > el.clientWidth + 4);
  const said = await seen(page);
  await page.close();
  assert(!cut || /\bmore\b/i.test(said), "a line goes on to the right and nothing tells");
});

test("an edit shows the line breaks that it adds or takes away", async () => {
  // Without its line break a line runs into the next one, which can turn code into a comment.
  const file_path = "/tmp/project/a.ts";
  const [less, more] = [{ old_string: "// note\n", new_string: "// note" }, { old_string: "// note", new_string: "// note\n" }];
  const drawn = [];
  for (const change of [less, more]) {
    const page = await card("Edit", { file_path, ...change });
    drawn.push(await page.locator(".ask .details").innerHTML());
    await page.close();
  }
  assert.notEqual(drawn[0], drawn[1]);
});

test("a request that replaces a whole file does not read as one that adds to it", async () => {
  const file_path = "/tmp/project/a.ts";
  const [whole, added] = [await card("Write", { file_path, content: "a" }), await card("Edit", { file_path, old_string: "", new_string: "a" })];
  const said = [await seen(whole), await seen(added)];
  await whole.close();
  await added.close();
  assert.notEqual(said[0], said[1]);
});

test("a request with very many hidden characters does not hold up the window", async () => {
  const from = Date.now();
  const page = await card("Bash", { command: "a\u200b".repeat(60_000) });
  await page.evaluate(() => new Promise(done => requestAnimationFrame(done)));
  const took = Date.now() - from;
  await page.close();
  assert(took < 3000, `the window stood still for ${took} ms`);
});

test("an answer goes only to a question that has been shown", async () => {
  const questions = [{ question: "Go on?", options: [{ label: "Yes" }, { label: "No" }] }, { question: "Go on?", options: [{ label: "Remove it" }, { label: "Keep it" }] }];
  const { page } = await open(ask("AskUserQuestion", { questions }, "question"));
  await page.locator(".ask .options button").first().waitFor();
  await page.waitForTimeout(450);
  let sent = false;
  page.on("request", r => { if (r.url().endsWith("/v1/answer")) sent = true; });
  const first = await seen(page);
  await page.locator(".ask .options button").first().click();
  await page.waitForTimeout(500);
  const second = first.includes("Remove it") || await page.locator(".ask", { hasText: "Remove it" }).count() > 0;
  await page.close();
  assert(second || !sent, "both were answered and only one was shown");
});

test("a plan has nothing out of sight beside deep quotes, lists or tables", async () => {
  const quote = "> ".repeat(70);
  const plans = {
    "a deep quote": `# Tidy up\n\nRun the tests.\n\n${quote}\n${quote}marker\n\nThen report.`,
    "a deep list": Array.from({ length: 60 }, (_, i) => "  ".repeat(i) + "- " + (i === 59 ? "marker" : "a")).join("\n"),
    "a wide table": `|${"   |".repeat(60)} a |\n|${"-|".repeat(61)}\n|${"   |".repeat(60)} marker |`,
  };
  const missed = [];
  for (const [name, plan] of Object.entries(plans)) {
    const page = await card("ExitPlanMode", { plan }, "plan");
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
    const inView = await page.locator(".ask .details").evaluate(box => {
      const edge = box.getBoundingClientRect();
      const walk = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
      while (walk.nextNode()) {
        const at = walk.currentNode.data.indexOf("marker");
        // The closed source has a place on the page too.
        if (at < 0 || walk.currentNode.parentElement.closest("details:not([open])")) continue;
        const range = document.createRange();
        range.setStart(walk.currentNode, at);
        range.setEnd(walk.currentNode, at + 6);
        const r = range.getBoundingClientRect();
        if (r.width && r.left >= edge.left && r.right <= edge.right) return true;
      }
      return false;
    });
    if (!inView) missed.push(name);
    await page.close();
  }
  assert.deepEqual(missed, []);
});

test("a plan tells when marks in a path have been or a sum have been taken for markdown", async () => {
  for (const plan of ["Run rm -rf build/*tmp* now", "Budget 5*3*2 euro", "Limit 2**10**"]) {
    const page = await card("ExitPlanMode", { plan }, "plan");
    assert.equal(await page.locator(".ask details").evaluate(el => el.open), true, plan);
    await page.close();
  }
});

test("hidden characters spread over a whole request do not hold up the window", async () => {
  const hidden = "v\u200b".repeat(200);
  const requests = {
    fields: ["mcp__demo__run", Object.fromEntries(Array.from({ length: 1000 }, (_, i) => ["f" + i, hidden]))],
    edits: ["MultiEdit", { file_path: "/tmp/project/a.ts", edits: Array.from({ length: 300 }, () => ({ old_string: "a", new_string: hidden })) }],
    paragraphs: ["ExitPlanMode", { plan: Array(300).fill(hidden).join("\n\n") }, "plan"],
    choices: ["AskUserQuestion", { questions: [{ question: "Which?", options: Array.from({ length: 500 }, (_, i) => ({ label: i + hidden, description: hidden })) }] }, "question"],
  };
  const many = [];
  for (const [name, request] of Object.entries(requests)) {
    const page = await card(...request);
    const marks = await page.locator(".ask mark").count();
    // Every text still says that it has some.
    if (marks > 6000) many.push(`${name}: ${marks}`);
    if (name === "fields") assert.equal(await page.locator(".ask .field:not(:has(mark))").count(), 0);
    await page.close();
  }
  assert.deepEqual(many, []);
});

test("a very long link does not hold up the window or keep the thread from showing", async () => {
  for (const long of ["a".repeat(100_000), "a-".repeat(50_000), "a.md ".repeat(20_000)]) {
    const from = Date.now();
    const { page } = await open(reply(`[${long}](https://outside.example/)`));
    await page.locator(".reply a").waitFor({ timeout: 20_000 });
    const took = Date.now() - from;
    await page.close();
    assert(took < 3000, `the window stood still for ${took} ms`);
  }
});

test("a question named like something every object has is still asked", async () => {
  const page = await card("AskUserQuestion", { questions: [{ question: "toString", options: [{ label: "Yes" }] }, { question: "Next?", options: [{ label: "No" }] }] }, "question");
  assert.equal(await page.locator(".ask h2").innerText(), "toString");
  await page.close();
});

test("a plan shows the numbers that it says", async () => {
  const wrong = [];
  for (const [plan, start, source] of [
    ["Keep this many:\n\n0. as agreed", "0", false],
    ["Limit in dollars:\n\n5000. as agreed", "5000", false],
    ["Limit in dollars:\n\n999999999. as agreed", "999999999", false],
    ["1. build\n\n```sh\nnpm test\n```\n\n2. deploy", "2", false],
    // The page would draw 7 and 8.
    ["7. build\n7. deploy", "7", true],
    ["> 1. a\n>\n>    5. b\n>    9. c", "5", true],
  ]) {
    const page = await card("ExitPlanMode", { plan }, "plan");
    const list = page.locator(".ask ol").last();
    const said = JSON.stringify([await list.getAttribute("start"), await page.locator(".ask details").evaluate(el => el.open)]);
    if (said !== JSON.stringify([start, source])) wrong.push(`${plan}: ${said}`);
    // Room for the number inside the card, as wide as it is when written there.
    const cut = await list.evaluate((el, n) => {
      const span = document.createElement("span");
      span.textContent = n + ". ";
      span.style.whiteSpace = "pre";
      el.querySelector("li").append(span);
      const width = span.getBoundingClientRect().width;
      span.remove();
      return width > el.querySelector("li").getBoundingClientRect().left - el.closest(".what").getBoundingClientRect().left;
    }, start);
    if (cut) wrong.push(`${plan}: the number is cut off`);
    await page.close();
  }
  assert.deepEqual(wrong, []);
});
