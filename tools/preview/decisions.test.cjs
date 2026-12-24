// Run against a prepared preview. Serve only local assets and fail on any network escape.
const { chromium, firefox, webkit } = require("playwright-core");
const assert = require("node:assert/strict");
const path = require("node:path");
const origin = "http://127.0.0.1:1430";

const enlarged = [{ zoom: "1.25" }, { fontSize: "24px" }];

async function jumpWheel(page, failures) {
  const view = page.locator("main .view");
  const jump = page.getByRole("button", { name: "Jump to bottom" });
  const position = () => view.evaluate(el => [el.scrollTop, el.scrollHeight - el.clientHeight, window.scrollY]);
  for (const action of ["click", "Enter", "Control+End"]) {
    await view.evaluate(el => { el.scrollTop = 0; });
    await jump.hover();
    // Start a new wheel gesture over the button, not over the banner.
    await page.waitForTimeout(500);
    const [, end, outer] = await position();
    await page.mouse.wheel(0, 8);
    await page.waitForTimeout(250);
    const [down, , after] = await position();
    if (down <= 0 || down >= end || after !== outer) {
      failures.push({ action, down, end, outer, after });
      return;
    }
    await page.mouse.wheel(0, -4);
    await page.waitForTimeout(250);
    const [up, , back] = await position();
    assert(up > 0 && up < down && back === outer, "Reverse wheel stays in the conversation");
    await jump.focus();
    assert.equal((await position())[0], up, "Focus preserves the chosen reading position");
    if (action === "click") await jump.click();
    else await page.keyboard.press(action);
    await page.waitForFunction(() => {
      const el = document.querySelector("main .view");
      return Math.abs(el.scrollHeight - el.clientHeight - el.scrollTop) < 2;
    }, null, { timeout: 2500 });
  }
}

async function zoomedQuestion(page) {
  const failures = [];
  for (const style of enlarged) {
    const result = await page.evaluate(async style => {
      const bar = document.querySelector("#demo");
      bar.removeAttribute("style");
      Object.assign(bar.style, style);
      await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => done())));
      const view = document.querySelector("main .view");
      const targets = ["#reset-note", "#reset", "#switch", ".view .answer p", ".ask pre",
        ".ask footer button:first-child", ".ask footer button:last-child", ".composer textarea"];
      const missed = [];
      for (const selector of targets) {
        const node = document.querySelector(selector);
        node.scrollIntoView({ block: "nearest" });
        const r = node.getBoundingClientRect();
        if (![r.top + 2, r.bottom - 2].every(y => node.contains(document.elementFromPoint(r.x + r.width / 2, y)))) missed.push(selector);
      }
      window.scrollTo(0, 0);
      return { height: view.clientHeight, missed };
    }, style);
    if (result.height < 40 || result.missed.length) failures.push({ style, ...result });
    // scrollIntoView can move even a hidden overflow area. Check real wheel input too.
    await page.mouse.move(150, 15);
    await page.mouse.wheel(0, 400);
    await page.waitForFunction(() => document.querySelector(".composer textarea").getBoundingClientRect().bottom <= innerHeight + 1,
      null, { timeout: 2500 });
    await jumpWheel(page, failures);
  }
  await page.locator("#demo").evaluate(el => el.removeAttribute("style"));
  assert.deepEqual(failures, [], "Open question at 320x300: " + JSON.stringify(failures));
}

async function longCommand(page) {
  const command = "tail -n 20 /" + "very-long-backup-directory/".repeat(22) + "LAST.log";
  await page.goto(origin);
  // Change this tab's example only, before the window reads the thread.
  await page.evaluate(text => { talks.review.at(-1).input.command = text; }, command);
  await page.locator("button.thread").filter({ hasText: "Review backup job" }).first().click();
  const pre = page.locator(".ask pre");
  await pre.waitFor();
  await page.evaluate(() => document.fonts.ready);
  assert.equal(await pre.textContent(), command);
  const failures = [];
  for (const [width, height, style] of [[1366,820],[1366,450],[390,844],[390,420],[430,932],[430,470],[320,568],[320,300],
    ...enlarged.map(style => [320,300,style])]) {
    await page.setViewportSize({ width, height });
    if (style) {
      await page.locator("#demo").evaluate((bar, style) => {
        bar.removeAttribute("style");
        Object.assign(bar.style, style);
      }, style);
      await page.locator(".composer textarea").focus();
      await page.locator(".composer textarea").scrollIntoViewIfNeeded();
    }
    const ok = await pre.evaluate(async el => {
      const area = el.closest(".what");
      const buttons = [...document.querySelectorAll(".ask footer button")];
      function visible(node) {
        const r = node.getBoundingClientRect();
        return [r.top + 2, r.bottom - 2].every(y => node.contains(document.elementFromPoint(r.left + r.width / 2, y)));
      }
      function readable(index) {
        const range = document.createRange();
        range.setStart(el.firstChild, index);
        range.setEnd(el.firstChild, index + 1);
        const r = range.getBoundingClientRect();
        return el.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      }
      area.scrollTop = 0;
      const first = readable(0);
      area.scrollTop = area.scrollHeight;
      if (!first || !readable(el.textContent.length - 1) || area.scrollWidth > area.clientWidth + 1 ||
          buttons.length !== 2 || !buttons.every(visible) || !visible(document.querySelector(".composer textarea"))) return false;
      // A hint appearing on focus must not move the button out from under a press.
      const button = buttons[0];
      const r = button.getBoundingClientRect();
      button.focus({ preventScroll: true });
      await new Promise(resolve => requestAnimationFrame(resolve));
      const stable = button.contains(document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2));
      button.blur();
      return stable;
    });
    if (!ok) failures.push([width, height, style]);
  }
  assert.deepEqual(failures, [], "Keep both buttons visible while reading the whole command at " + JSON.stringify(failures));
}

async function openLongRule(page) {
  const rule = "test-" + "x".repeat(591) + "-end";
  const command = "echo " + "command/".repeat(75);
  await page.setViewportSize({ width: 1366, height: 820 });
  await page.goto(origin);
  await page.evaluate(({ command, rule }) => {
    const ask = talks.review.at(-1);
    ask.input.command = command;
    ask.rules = [{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: rule }] }];
  }, { command, rule });
  await page.locator("button.thread").filter({ hasText: "Review backup job" }).first().click();
  const area = page.locator(".ask .what");
  const box = page.locator(".composer textarea");
  const buttons = page.locator(".ask footer button");
  await buttons.nth(2).waitFor();
  await page.evaluate(() => document.fonts.ready);
  return { area, box, buttons, rule };
}

// The preview refuses thread-wide approval. Record attempts before it can reject one.
async function confirmationKeys(page) {
  const failures = [];
  for (const [digit, key, choice] of [
    ["2", "Enter", "allow_thread"],
    ["3", "Space", "deny"],
    ["3", "Enter", "deny"],
  ]) {
    await openLongRule(page);
    await page.evaluate(() => {
      const send = window.fetch;
      window.choices = [];
      window.fetch = (url, options) => {
        if (String(url).endsWith("/answer")) window.choices.push(JSON.parse(options.body).choice);
        return send(url, options);
      };
    });
    const button = page.locator(".ask footer button").nth(Number(digit) - 1);
    const keyboard = page.keyboard;
    if (digit === "3" && key === "Enter") {
      await page.locator(".composer textarea").focus();
      await keyboard.press(digit);
    } else {
      await button.focus();
    }
    await page.setViewportSize({ width: 320, height: 300 });
    await page.waitForTimeout(450); // The card ignores its first 400 ms.
    const panel = page.locator(".decision");
    await panel.evaluate(el => el.scrollTop = 0);
    const hidden = () => button.evaluate(el => el.getBoundingClientRect().bottom > el.closest(".decision").getBoundingClientRect().bottom);
    assert.ok(await hidden(), "Start with a clipped selection " + choice);
    if (digit === "2") await keyboard.press("Control+Enter");
    await keyboard.down(key);
    await keyboard.down(key); // OS repeat, without releasing the original key.
    await keyboard.up(key);
    const choices = () => page.evaluate(() => window.choices);
    const attempts = await choices();
    if (attempts.length) {
      failures.push([key, choice, attempts]);
      continue;
    }
    assert.equal(await hidden(), false);
    await keyboard.press(key);
    assert.deepEqual(await choices(), [choice]);
  }
  assert.deepEqual(failures, [], "A hidden decision needs a fresh key press " + JSON.stringify(failures));
}

async function longRule(page) {
  const { area, box, buttons, rule } = await openLongRule(page);
  const failures = [];
  for (const [width, height] of [[1366,820],[390,844],[430,932],[320,568],[390,420],[430,470],[320,300]]) {
    await page.setViewportSize({ width, height });
    const label = width + "x" + height;
    const space = await area.evaluate(el => el.clientHeight);
    if (space < (height >= 800 ? 100 : 48)) failures.push([label, "command height", space]);
    await area.focus();
    await page.keyboard.press("Home");
    await page.keyboard.press("ArrowDown");
    if (!await area.evaluate(el => el.scrollTop > 0) || await page.locator(".ask .marked").count()) failures.push([label, "arrow"]);
    await page.keyboard.press("End");
    const readable = await area.evaluate((el, rule) => {
      const last = el.querySelector(".covers")?.lastChild;
      if (!last?.textContent.endsWith(rule)) return false;
      const r = document.createRange();
      r.setStart(last, last.length - 1);
      r.setEnd(last, last.length);
      const rect = r.getBoundingClientRect();
      return el.contains(document.elementFromPoint(rect.x + 2, rect.y + 5)) && el.scrollWidth <= el.clientWidth + 1;
    }, rule);
    if (!readable) failures.push([label, "rule end"]);
    await page.keyboard.press("Home");
    await box.focus();
    for (const digit of ["1", "2", "3"]) {
      await page.keyboard.press(digit);
      const visible = await buttons.nth(Number(digit) - 1).evaluate(el => {
        const r = el.getBoundingClientRect();
        return el.classList.contains("marked") && [r.top + 2, r.bottom - 2].every(y =>
          el.contains(document.elementFromPoint(r.left + r.width / 2, y)));
      });
      if (!visible) failures.push([label, "hidden", digit]);
    }
    await page.keyboard.press("Escape");
  }
  await page.waitForTimeout(450);
  await page.keyboard.press("3");
  await page.locator(".decision").evaluate(el => el.scrollTop = 0);
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => talks.review.find(i => i.kind === "ask").status), "open", "Reveal the hidden choice first");
  await page.keyboard.press("Enter");
  await page.getByText("No command ran.", { exact: false }).first().waitFor();
  assert.equal(await page.evaluate(() => talks.review.find(i => i.kind === "ask").status), "denied");
  assert.deepEqual(failures, [], "Long permission rule " + JSON.stringify(failures));
}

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
  await page.goto(origin);
  await page.locator("button.thread").filter({ hasText: "Review backup job" }).first().click();
  await page.locator(".ask pre").waitFor();
  await page.setViewportSize({ width: 320, height: 300 });
  await page.evaluate(() => document.fonts.ready);
  await zoomedQuestion(page);
  await page.setViewportSize({ width: 1366, height: 820 });
  await longCommand(page);
  await longRule(page);
  await confirmationKeys(page);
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
