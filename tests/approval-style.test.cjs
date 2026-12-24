// Port-free visual regression for the built approval window. Run from the repository root.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium, firefox, webkit } = require("playwright-core");

const sizes = [[1360, 850], [3440, 1320], [760, 480]];
const command = "tail -n 20 backup.log";
const now = Date.now();
const base = { cwd: "/tmp/styr-next", created: now, updated: now, state: "idle" };
const threads = [
  { ...base, id: "review", title: "Review backup job", state: "needs_you",
    wants: { what: "permission", tool: "Bash", text: command } },
  { ...base, id: "reply", title: "Review logging", unread: true },
  { ...base, id: "running", title: "Test restart on Windows", state: "working", activity: { phase: "thinking", since: now } },
  { ...base, id: "draft", title: "Keep drafts when switching threads", updated: now - 180000 },
  { ...base, id: "long", title: "Long conversations", updated: now - 240000 },
];
const items = [
  { id: 1, ts: now, kind: "user", uuid: "request", images: [], status: "read", text: "Check last night’s backup." },
  { id: 2, ts: now, kind: "text", done: true, text: "I’d like to read the last 20 lines of the report." },
  { id: 3, ts: now, kind: "ask", request: "test", status: "open", what: "permission", tool: "Bash", input: { command },
    rules: [{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: "tail:*" }] }] },
];

const retry = "Continue where you left off.";
const original = "Fortsätt där du var.";
const history = [
  { id: 1, ts: now, kind: "user", uuid: "en", images: [7], status: "read", text: retry },
  { id: 2, ts: now, kind: "user", uuid: "sv", images: [8], status: "read", text: original },
  { id: 3, ts: now, kind: "tool", name: "Grep", tool_id: "find", status: "ok", images: [],
    input: { pattern: "test", path: "/tmp/Åland" }, output: "" },
  { id: 4, ts: now, kind: "turn", result: "failed", error: "fixture", ms: 100 },
];

// A saved choice records an attempt even when the agent never received it.
const unconfirmed = ["allow", "allow_thread", "deny"].flatMap((choice, i) => {
  const tool_id = "tool-" + i;
  return [
    { id: 2*i+1, ts: now, kind: "tool", name: "Bash", tool_id, status: "stopped", images: [], input: { command }, output: "" },
    { ...items[2], id: 2*i+2, tool_id, request: choice, status: "gone", answer: { choice } },
  ];
});

// Each group is separated by a text. Only what finished may be told as done.
const labels = (() => {
  const all = [];
  let ts = now - 600000;
  const add = item => all.push({ id: all.length + 1, ts, ...item });
  // The groups do not overlap in time, so one question cannot explain another group's missing time.
  const say = text => (ts += 20000) && add({ kind: "text", done: true, text });
  const tool = (tool_id, status, name, input, output = "") => add({ kind: "tool", tool_id, status, name, input, output,
    images: [], inside: null, steps: 0, ended: status === "running" ? null : ts + 8000 });
  const ask = (tool_id, status, answer, command = "npm test", over = {}) => add({ kind: "ask", request: "r" + all.length, tool_id, status, what: "permission", tool: "Bash",
    input: { command }, rules: [], reason: null, answer: answer && { message: null, answers: null, ...answer }, ...over });
  const run = { command: "npm test" }, edit = { file_path: "/tmp/styr-next/app.ts", old_string: "a", new_string: "b" };
  say("Denied command"); tool("t1", "failed", "Bash", run); ask("t1", "denied", { choice: "deny" });
  const about = { tool: "Edit", input: edit };
  say("Denied edit"); tool("t2", "failed", "Edit", edit); ask("t2", "denied", { choice: "deny" }, "", about);
  say("Stopped while asking"); tool("t3", "stopped", "Bash", run); ask("t3", "denied", null);
  say("Stopped while running"); tool("t4", "stopped", "Bash", run);
  say("Failed edit"); tool("t5", "failed", "Edit", edit, "No match");
  say("Mixed group"); tool("t6", "ok", "Read", { file_path: "/tmp/styr-next/kept.ts" });
  tool("t7", "failed", "Edit", edit); ask("t7", "denied", { choice: "deny" }, "", about); tool("t8", "stopped", "Bash", run);
  say("Unfinished group"); tool("t9", "failed", "Edit", edit); ask("t9", "denied", { choice: "deny" }, "", about); tool("t10", "stopped", "Bash", run);
  say("Refusal alone"); ask(null, "denied", { choice: "deny", message: "Nej, vänta" }, "git fetch");
  say("Refusal with its tool"); tool("t11", "failed", "Bash", run); ask("t11", "denied", { choice: "deny", message: "Inte nu" });
  const question = { what: "question", tool: "AskUserQuestion", input: { questions: [{ question: "Which colour?" }] } };
  const plan = { what: "plan", tool: "ExitPlanMode", input: { plan: "Tidy up" } };
  for (const [title, status] of [["Stopped", "denied"], ["Closed", "gone"]]) {
    say(title + " permission"); ask(null, status, null);
    say(title + " question"); ask(null, status, null, "", question);
    say(title + " plan"); ask(null, status, null, "", plan);
  }
  say("Finished command"); tool("t12", "ok", "Bash", run);
  // The agent used the same tool ID again.
  const again = (first, second) => { tool("r" + all.length, "failed", "Bash", run); const id = all.at(-1).tool_id; first(id); ts += 9000; tool(id, "ok", "Bash", run); second(id); };
  const no = id => ask(id, "denied", { choice: "deny" }), yes = id => ask(id, "allowed", { choice: "allow" });
  say("Denied, then not asked group"); again(no, () => {});
  say("Denied, then allowed group"); again(no, yes);
  say("Decision between uses"); again(id => { ts += 8500; no(id); }, () => {});
  // The server clips a long input in the tool row at 20,000 bytes, but keeps the question's whole.
  const long = "a".repeat(20001), cut = long.slice(1) + "\n… (1 more characters)";
  const content = { file_path: "/tmp/styr-next/big.txt", content: long };
  say("Pending long file group"); tool("t14", "ok", "Read", { file_path: "/tmp/styr-next/kept.ts" });
  tool("t15", "running", "Write", { ...content, content: cut }); ask("t15", "open", null, "", { tool: "Write", input: content });
  say("Pending long command"); tool("t16", "running", "Bash", { command: "cat <<EOF\n" + cut.slice(10) }); ask("t16", "open", null, "cat <<EOF\n" + long.slice(10));
  // A decision or question that came before another use of the same engine ID.
  const overlap = (n, status, answer) => {
    tool("o" + n, "stopped", "Bash", run); all.at(-1).outcome_unknown = true; ask("o" + n, status, answer);
    tool("p" + n, "stopped", "Bash", run); all.at(-1).outcome_unknown = true;
  };
  say("Allowed, then overlap group"); overlap(1, "allowed", { choice: "allow" });
  say("Denied, then overlap group"); overlap(2, "denied", { choice: "deny" });
  say("Asked, then overlap group"); overlap(3, "open", null);
  say("Every overlap group"); overlap(4, "allowed", { choice: "allow" }); overlap(5, "denied", { choice: "deny" }); overlap(6, "open", null);
  tool("t17", "running", "Bash", run);
  say("Pending command"); tool("t13", "running", "Bash", run); ask("t13", "open", null);
  return all;
})();

async function toolLabels(page) {
  page.setDefaultTimeout(20000);
  await page.routeWebSocket("**/ws", ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))));
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads: [threads[0]], folders: [], decision_ids: 1, claude: true } });
    if (url.pathname === "/api/threads/review") return route.fulfill({ json: { rev: 1, items: labels } });
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    if (url.origin !== "http://127.0.0.1:1430") return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
  await page.locator("nav .thread").first().click();
  await page.locator(".row.answer").first().waitFor();
  const after = text => page.locator(".row.answer").filter({ hasText: text }).locator("xpath=following-sibling::*[1]");
  const plain = text => text.replace(/\s+/g, " ").trim();
  const said = {};
  for (const { text } of labels.filter(i => i.kind === "text")) {
    const row = after(text);
    said[text] = plain(await row.innerText());
    const line = row.locator("button").first();
    if (!await line.count()) continue;
    await line.click();
    said[text + ", opened"] = plain(await row.innerText()).slice(said[text].length).trim();
    if (!/group/.test(text)) await line.click();
  }
  const size = "+1 −1";
  assert.deepEqual(said, {
    "Denied command": "Run npm test · you denied", "Denied command, opened": "npm test Not run",
    "Denied edit": `Edit app.ts ${size} · you denied`, "Denied edit, opened": "app.ts - a + b",
    "Stopped while asking": "Run npm test · stopped", "Stopped while asking, opened": "npm test Stopped before completion",
    "Stopped while running": "Run npm test · stopped · 8 s", "Stopped while running, opened": "npm test Stopped before completion",
    "Failed edit": `Edit app.ts ${size} · failed · 8 s`, "Failed edit, opened": "app.ts - a + b No match",
    "Mixed group": "Read kept.ts · you denied 1 · 1 stopped",
    "Mixed group, opened": `Read kept.ts Edit app.ts ${size} · you denied Run npm test · stopped`,
    "Unfinished group": "2 steps · you denied 1 · 1 stopped",
    "Unfinished group, opened": `Edit app.ts ${size} · you denied Run npm test · stopped`,
    "Refusal alone": "You denied git fetch and replied: Nej, vänta",
    "Refusal with its tool": "Run npm test · you denied", "Refusal with its tool, opened": "npm test Not run",
    "Stopped permission": "Stopped without a confirmed answer about npm test",
    "Stopped question": "Which colour? Stopped without a confirmed answer",
    "Stopped plan": "Tidy up Stopped without a confirmed answer",
    "Closed permission": "Closed without a confirmed answer about npm test",
    "Closed question": "Which colour? Closed without a confirmed answer",
    "Closed plan": "Tidy up Closed without a confirmed answer",
    "Finished command": "Ran npm test · 8 s", "Finished command, opened": "npm test Done. No output.",
    "Denied, then not asked group": "Ran a command · you denied 1",
    "Denied, then not asked group, opened": "Run npm test · you denied Ran npm test",
    "Denied, then allowed group": "Ran a command · you allowed 1 · you denied 1",
    "Denied, then allowed group, opened": "Run npm test · you denied Ran npm test · you allowed",
    "Decision between uses": "Run npm test · failed · 8 s", "Decision between uses, opened": "npm test Failed. No output.",
    "Pending long file group": "Read kept.ts · 1 not finished",
    "Pending long file group, opened": "Read kept.ts Write big.txt +2 −0 · not finished",
    "Pending long command": "Run cat <<EOF · not finished",
    "Pending long command, opened": "cat <<EOF " + "a".repeat(19990) + " … (1 more characters)",
    "Allowed, then overlap group": "2 steps · you allowed 1 · 2 outcomes unknown",
    "Allowed, then overlap group, opened": "Run npm test · outcome unknown · you allowed Run npm test · outcome unknown",
    "Denied, then overlap group": "2 steps · you denied 1 · 2 outcomes unknown",
    "Denied, then overlap group, opened": "Run npm test · outcome unknown · you denied Run npm test · outcome unknown",
    "Asked, then overlap group": "2 steps · 1 waiting for you · 2 outcomes unknown",
    "Asked, then overlap group, opened": "Run npm test · outcome unknown · waiting for you Run npm test · outcome unknown",
    "Every overlap group": "7 steps · you allowed 1 · you denied 1 · 1 waiting for you · 6 outcomes unknown · 1 running",
    "Every overlap group, opened": "Run npm test · outcome unknown · you allowed Run npm test · outcome unknown Run npm test · outcome unknown · you denied Run npm test · outcome unknown Run npm test · outcome unknown · waiting for you Run npm test · outcome unknown Running npm test",
    "Pending command": "Run npm test · waiting for you", "Pending command, opened": "npm test",
  });
  // Only the one plain running tool shows the ring for work, none that waits or whose outcome is unknown.
  assert.equal(await page.locator(".tool .mark.working").count(), 1);
  if (process.env.SHOTS) await page.screenshot({ path: process.env.SHOTS + "-labels.png" });
}

async function probe(page, name) {
  const answers = [];
  page.on("request", r => {
    if (new URL(r.url()).pathname.endsWith("/answer")) answers.push(r.postDataJSON().choice);
  });
  page.setDefaultTimeout(20000);
  await page.routeWebSocket("**/ws", ws => ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" }))));
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    // WebKit also routes the local object URLs used by Picture.
    if (url.protocol === "blob:" && url.origin === "http://127.0.0.1:1430") return route.continue();
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads, folders: [], decision_ids: 1, claude: true } });
    if (url.pathname === "/api/threads/draft") return route.fulfill({ json: { rev: 1, items: history } });
    if (url.pathname === "/api/threads/long") return route.fulfill({ json: { rev: 1, items: unconfirmed } });
    if (url.pathname.startsWith("/api/images/")) {
      return route.fulfill({ contentType: "image/svg+xml", body: '<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"/>' });
    }
    if (url.pathname.startsWith("/api/threads/")) {
      return route.fulfill({ json: { rev: 1, items: url.pathname.endsWith("/review") ? items : [] } });
    }
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    if (url.origin !== "http://127.0.0.1:1430") return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
  const row = id => page.locator("nav .thread").filter({ hasText: threads.find(t => t.id === id).title });
  await row("review").click();
  await page.locator(".ask pre").waitFor();
  const scope = await page.locator(".ask .covers").innerText();
  assert.equal(await page.getByRole("button", { name: /Allow in this thread/ }).count(), 1);
  await page.mouse.move(0, 0);
  await page.evaluate(() => document.fonts.ready);
  for (const [width, height] of sizes) {
    await page.setViewportSize({ width, height });
    if (process.env.SHOTS) await page.screenshot({ path: process.env.SHOTS + "-" + name + "-" + width + ".png" });
  }
  const style = (el, prop) => el.evaluate((node, key) => getComputedStyle(node)[key], prop);
  for (const [selector, prop] of [[".thread.here","backgroundColor"],[".head.you","color"],[".decision","borderTopColor"],
    [".ask","backgroundColor"],[".ask h2","color"],[".ask pre","color"]]) {
    const rgb = (await style(page.locator(selector), prop)).match(/\d+/g).slice(0, 3).map(Number);
    assert(Math.max(...rgb) - Math.min(...rgb) <= 4, selector + " must be neutral");
  }
  assert.match(await row("reply").innerText(), /Unread reply/);
  assert.match(await row("running").innerText(), /Thinking/);
  assert.notEqual(await style(page.locator(".ask .main"), "backgroundColor"), await style(page.locator(".ask .quiet"), "backgroundColor"));
  for (const [width, height] of sizes) {
    await page.setViewportSize({ width, height });
    if (width >= 1360) {
      const current = row("review");
      const project = await current.locator(".project").boundingBox();
      const status = await current.locator(".meta").boundingBox();
      assert(Math.abs(project.y - status.y) < 3, "Short status fits beside its project");
      const weight = id => style(row(id).locator(".title"), "fontWeight").then(Number);
      assert(await weight("review") > await weight("draft"), "Selected title stands out without colour");
      const left = await page.locator("main > header .names, .view .row.answer, .decision, .composer")
        .evaluateAll(els => els.map(el => el.getBoundingClientRect().left));
      assert.equal(left.length, 4);
      assert(Math.max(...left) - Math.min(...left) <= 2, "One reading column");
      assert.match(await page.locator(".now .stop").innerText(), /Stop agent/);
    }
    for (const id of ["review", "reply", "running"]) {
      const lamp = await row(id).locator(".signal").boundingBox();
      const bounds = await row(id).boundingBox();
      assert(lamp.width <= 12 && bounds.x + bounds.width - lamp.x < 32, id + " status on the right");
    }
    for (const button of await page.locator(".ask footer button").all()) {
      const rect = await button.boundingBox();
      assert(rect.x + rect.width <= width && rect.y + rect.height <= height);
    }
  }
  await page.locator(".foot textarea").focus();
  await page.keyboard.press("ArrowUp");
  assert.match(await page.locator(".ask .marked.main").innerText(), /Deny/);
  await page.keyboard.press("Escape");
  // Wait past the card's accidental input guard before checking the actual decision.
  await page.waitForTimeout(450);
  await page.locator(".ask footer button").first().focus();
  await page.keyboard.press("ArrowUp");
  assert.match(await page.locator(".ask .marked").innerText(), /Deny/);
  await page.keyboard.press("Escape");
  assert(await page.locator(".foot textarea").evaluate(el => el === document.activeElement), "Escape clears decision focus");
  await page.keyboard.press("Enter");
  await page.locator(".ask footer button").first().focus();
  await page.keyboard.press("ArrowUp");
  const sent = page.waitForRequest("**/answer");
  await page.keyboard.press("Enter");
  assert.equal((await sent).postDataJSON().choice, "deny");
  assert.deepEqual(answers, ["deny"]);
  const selection = await style(row("review"), "backgroundColor");
  await row("running").click();
  assert.equal(await style(row("running"), "backgroundColor"), selection);
  await page.keyboard.press("Control+k");
  await page.keyboard.press("Tab");
  assert(await row("review").evaluate(el => el.matches(":focus-visible") && getComputedStyle(el).outlineStyle !== "none"));
  await row("draft").click();
  await page.locator(".tool .line").click();
  const pathText = await page.locator(".tool pre.command").textContent();
  const messages = page.locator(".row.mine .box");
  const texts = await messages.locator("p").allTextContents();
  assert.deepEqual({ scope, pathText, texts }, {
    scope: "What “Allow in this thread” would permit\nall commands starting with tail",
    pathText: "Searched for: test\nPath: /tmp/Åland",
    texts: [retry, original],
  });
  for (const message of await messages.all()) {
    const image = message.locator("button img");
    await image.waitFor();
    assert.equal(await image.evaluate(async el => { await el.decode(); return el.naturalWidth; }), 2);
  }
  const resend = page.waitForRequest("**/draft/send");
  await page.getByRole("button", { name: "Try again", exact: true }).click();
  const payload = (await resend).postDataJSON();
  assert.equal(payload.text, retry);
  assert.deepEqual(payload.images, []);
  await row("long").click();
  await page.locator("main .tool").nth(2).waitFor();
  const transcript = await page.locator("main").innerText();
  assert.doesNotMatch(transcript, /you allowed|you denied/i);
  assert.equal(transcript.match(/Delivery of your answer could not be confirmed/g)?.length, 3);
  console.log(name, "neutral selections, approval, focus and status placement passed at all three widths");
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    if (process.argv[2] === "chrome" && name !== "chrome") continue;
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      await probe(await browser.newPage(), name);
      await toolLabels(await browser.newPage());
      console.log(name, "tool labels claim only what finished");
    }
    finally { await browser.close(); }
    require("./probe-result.cjs")("approval-style", name);
  }
})();
