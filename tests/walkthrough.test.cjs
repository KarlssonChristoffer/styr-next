// Faults found by using Styr as its user does. Each case also covers its fix. Name one to run only that.
// Runs the built window against a private loopback styrd and fake_claude for each case, with scratch data only.
// What happened is read from the database. Needs `cargo build -p styrd`, the built app and playwright-core on NODE_PATH.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { DatabaseSync } = require("node:sqlite");
const { setTimeout: sleep } = require("node:timers/promises");
const { engines, launch, port } = require("./setup.cjs");

const fake = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug", "fake_claude");
const styrd = path.join(path.dirname(fake), "styrd");
const dist = path.resolve("app/dist");
const OWN = "The page should thank the customer by name";
let windowOrigin;

// The pretend agent asks one question at a time. The real one can ask several in one request.
const several = `#!${process.execPath}
const child = require("node:child_process").spawn(${JSON.stringify(fake)}, process.argv.slice(2), { stdio: ["pipe", "pipe", "inherit"] });
process.stdin.pipe(child.stdin);
child.on("exit", code => process.exit(code ?? 1));
const options = [{ label: "Yes" }, { label: "No" }];
const questions = ["Publish it today?", "Delete the old page?", "Tell everyone?"].map(question => ({ question, options, multiSelect: process.env.FAKE_MULTI === "1" }));
require("node:readline").createInterface({ input: child.stdout }).on("line", line => {
  const m = JSON.parse(line);
  if (m.request?.tool_name === "AskUserQuestion") m.request.input = { questions };
  console.log(JSON.stringify(m));
});
`;

async function until(what, get) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (got) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

/** Shows a request and waits until its card takes answers: it ignores the first 400 ms. */
async function asks({ page, box }, text) {
  await box.fill(text);
  await box.press("Enter");
  await page.locator(".ask").waitFor();
  await sleep(500);
}
/** Another window on the open thread, with its question. `first` runs in it before Styr does. */
async function second(t, first) {
  const page = await t.page.context().newPage();
  if (first) await page.addInitScript(first);
  page.setDefaultTimeout(8000);
  await page.goto(t.url);
  await page.locator(".ask").waitFor();
  await sleep(500);
  return page;
}
const boxOf = page => page.locator("main .composer textarea");
/** Answers the question the window shows, with its first option or in words, and notes it as the latest choice. */
async function choose(page, chosen, words) {
  const question = await heading(page);
  if (words) {
    await boxOf(page).fill(words);
    await boxOf(page).press("Enter");
  } else await page.locator(".ask .options button").first().click();
  await sleep(500);
  // Words that are still in the box were not taken as an answer.
  if (!words || await boxOf(page).inputValue() !== words) chosen[question] = words ?? "Yes";
}
const heading = page => page.locator(".ask h2").innerText();

/** The user's words must be in the message box, in the thread or on their way to the agent. */
async function kept({ page, box, asked, decisions }) {
  if (await page.locator(".ask").count() && await heading(page) !== asked) {
    // The card remembers the first answer. Finish, and see that it is sent with the others.
    await page.locator(".ask .options button").first().click();
    await sleep(500);
    await page.locator(".ask .options button").first().click();
    await until("the answers are saved", () => decisions()[0].status === "answered");
  }
  const shown = await page.locator("main").innerText() + await box.inputValue() + JSON.stringify(decisions());
  assert.ok(shown.includes(OWN), "the user's own words are nowhere to be found");
}

const cases = {
  // The card shows a digit on each button. After a click in the thread, no field has focus.
  "1 and Enter after a click in the thread does not deny a command": async t => {
    await asks(t, "lov");
    await t.page.locator("main .row.mine").first().click();
    await t.page.keyboard.press("1");
    await t.page.keyboard.press("Enter");
    await sleep(700);
    const [{ status, answer }] = t.decisions();
    assert.ok(status !== "denied", `the user chose 1, Allow once. Saved: ${status} ${JSON.stringify(answer)}`);
  },
  "2 and Enter after a click in the thread does not answer a question with the digit": async t => {
    await asks(t, "fråga");
    await t.page.locator("main .row.mine").first().click();
    await t.page.keyboard.press("2");
    await t.page.keyboard.press("Enter");
    await sleep(700);
    assert.ok(!Object.values(t.decisions()[0].answer?.answers ?? {}).includes("2"), "the agent got the digit, not option 2");
  },
  "1 and Enter allows a command with focus in the thread list or the request details": async t => {
    for (const [n, selector] of ["nav button.thread", ".ask .what"].entries()) {
      await asks(t, "lov " + n);
      await t.page.locator(selector).first().evaluate(el => { el.tabIndex = 0; el.focus(); });
      await t.page.keyboard.press("1");
      assert.match(await t.page.locator(".ask .marked").innerText(), /Allow once/);
      assert.equal(await t.box.inputValue(), "", "the digit is a choice, not a message");
      await t.page.keyboard.press("Enter");
      await until("the command is allowed", () => t.decisions()[n].status === "allowed");
      await until("the turn ends", () => t.thread().state === "idle");
    }
  },
  "a digit does nothing with a menu open": async t => {
    await asks(t, "lov");
    await t.page.getByRole("button", { name: "Agent permissions" }).click();
    await t.page.keyboard.press("2");
    assert.equal(await t.page.locator(".ask .marked").count(), 0);
    assert.equal(await t.box.inputValue(), "");
  },
  "a message that is only a digit does not deny a command": async t => {
    await asks(t, "lov");
    await t.box.fill("1");
    await t.box.press("Enter");
    await sleep(500);
    assert.equal(t.decisions()[0].status, "open");
    assert.equal(await t.box.inputValue(), "1");
  },
  "2 and Enter with several questions answers with option 2 when option 1 has focus": async t => {
    await asks(t, "fråga");
    for (let n = 0; n < 3; n++) {
      await t.page.locator(".ask .options button").first().focus();
      await t.page.keyboard.press("2");
      await t.page.keyboard.press("Enter");
      await sleep(500);
    }
    assert.deepEqual(Object.values(t.decisions()[0].answer.answers), ["No", "No", "No"]);
  },
  "Enter takes the highlighted one of several options after a click on another": async t => {
    await asks(t, "fråga");
    const options = t.page.locator(".ask .options button");
    const ticked = () => options.evaluateAll(all => all.map(o => o.ariaPressed));
    await t.page.keyboard.press("2");
    await options.first().click();
    assert.match(await t.page.locator(".ask .options .marked").innerText(), /No/);
    await t.page.keyboard.press("Enter");
    assert.deepEqual(await ticked(), ["true", "true"]);
    await t.page.keyboard.press("Space");
    assert.deepEqual(await ticked(), ["true", "false"], "Space does the same");
    // A press that ends beside the option gives it focus without a click.
    const box = await options.first().boundingBox();
    await t.page.mouse.move(box.x + 60, box.y + 10);
    await t.page.mouse.down();
    await t.page.mouse.move(box.x + 60, 5);
    await t.page.mouse.up();
    await t.page.keyboard.press("Enter");
    assert.deepEqual(await ticked(), ["true", "false"], "the first press only shows which option has focus");
    assert.match(await t.page.locator(".ask .options .marked").innerText(), /Yes/);
    await t.page.keyboard.press("Enter");
    assert.deepEqual(await ticked(), ["false", "false"]);
  },
  "an answer in the user's own words survives a reload before the last question": async t => {
    await asks(t, "fråga");
    const asked = await heading(t.page);
    await t.box.fill(OWN);
    await t.box.press("Enter");
    await until("the next question", async () => await heading(t.page) !== asked);
    await t.page.reload();
    await t.page.locator(".ask").waitFor();
    await sleep(500);
    await kept({ ...t, asked });
  },
  "an answer in the user's own words survives a stop before the last question": async t => {
    await asks(t, "fråga");
    const asked = await heading(t.page);
    await t.box.fill(OWN);
    await t.box.press("Enter");
    await until("the next question", async () => await heading(t.page) !== asked);
    await t.page.getByRole("button", { name: "Stop agent" }).click();
    await until("the question closes", () => t.decisions()[0].status !== "open");
    await sleep(500);
    await kept({ ...t, asked });
  },
  "the last of several answers comes back once in the user's own words when it could not be sent": async t => {
    await asks(t, "fråga");
    for (let n = 0; n < 2; n++) {
      await t.page.locator(".ask .options button").first().click();
      await sleep(500);
    }
    await t.page.route("**/v1/answer", route => route.abort());
    await t.box.fill(OWN);
    await t.box.press("Enter");
    await until("the words are back", async () => await t.box.inputValue() === OWN);
    assert.equal(t.decisions()[0].status, "open");
    await t.page.reload();
    await t.page.locator(".ask").waitFor();
    await sleep(500);
    assert.equal(await heading(t.page), "Tell everyone?", "the answers before it are still there");
    assert.equal(await t.box.inputValue(), OWN);
    assert.equal(t.decisions()[0].status, "open", "nothing is sent without the user");
    await t.page.unroute("**/v1/answer");
    await t.box.press("Enter");
    await until("the answers are saved", () => t.decisions()[0].status === "answered");
    assert.deepEqual(Object.values(t.decisions()[0].answer.answers), ["Yes", "Yes", OWN]);
    await sleep(300);
    assert.equal(await t.box.inputValue(), "");
  },
  "a second window can send after the first one answers several questions": async t => {
    await asks(t, "fråga");
    const option = page => page.locator(".ask .options button").first().click();
    await option(t.page);
    await sleep(500);
    const other = await t.page.context().newPage();
    await other.goto(t.url);
    other.setDefaultTimeout(8000);
    await other.locator("nav button.thread").first().click();
    await other.locator(".ask").waitFor();
    for (let n = 0; n < 2; n++) {
      await option(t.page);
      await sleep(500);
    }
    await until("the turn ends", () => t.thread().state === "idle");
    await sleep(300);
    assert.equal(await other.locator(".recovery").count(), 0, "no draft changed");
    await other.locator("main .composer textarea").fill("hej");
    await other.locator("main .composer textarea").press("Enter");
    await other.locator("main .row.mine", { hasText: "hej" }).waitFor();
  },
  "the last choice in several windows is the one that is sent": async t => {
    await asks(t, "fråga");
    const other = await second(t), chosen = {};
    await choose(t.page, chosen, OWN);
    await choose(other, chosen);
    await other.reload();
    await other.locator(".ask").waitFor();
    await sleep(500);
    while (t.decisions()[0].status === "open") await choose(other, chosen);
    assert.deepEqual(t.decisions()[0].answer.answers, chosen);
  },
  "an answer in the user's own words on its way in several windows is not shown as unsent": async t => {
    await asks(t, "fråga");
    for (let n = 0; n < 2; n++) await choose(t.page, {});
    let release;
    const held = new Promise(resolve => (release = resolve));
    await t.page.route("**/v1/answer", async route => { await held; await route.continue(); });
    await t.box.fill(OWN);
    await t.box.press("Enter");
    await sleep(200);
    const other = await second(t);
    const early = await boxOf(other).inputValue();
    release();
    await until("the answer is taken", () => t.decisions()[0].status === "answered");
    await sleep(500);
    assert.deepEqual([early, await boxOf(other).inputValue(), await t.box.inputValue()], ["", "", ""], "the words are sent");
    assert.equal(Object.values(t.decisions()[0].answer.answers)[2], OWN);
  },
  "an answer in the user's own words comes back in several windows only when it was not taken": async t => {
    for (const taken of [true, false]) {
      await asks(t, "fråga " + taken);
      for (let n = 0; n < 2; n++) await choose(t.page, {});
      const other = await second(t);
      // The connection breaks right after the server has the answer, or before.
      await t.page.route("**/v1/answer", async route => { if (taken) await route.fetch(); await route.abort(); });
      await t.box.fill(OWN);
      await t.box.press("Enter");
      await sleep(1500);
      const shown = [await t.box.inputValue(), await boxOf(other).inputValue()];
      assert.equal(shown.filter(text => text.includes(OWN)).length, taken ? 0 : 1, `taken: ${taken}, shown: ${JSON.stringify(shown)}`);
      await other.close();
      await t.page.unroute("**/v1/answer");
      await t.page.reload();
      await until("the thread is back", () => t.page.locator("main .row.mine").count());
      await sleep(500);
      assert.equal(await t.box.inputValue(), taken ? "" : OWN);
    }
  },
  "Change takes back one of several answers, and own words return to the box": async t => {
    await asks(t, "fråga");
    const chosen = {}, asked = await heading(t.page);
    await choose(t.page, chosen, OWN);
    await choose(t.page, chosen);
    await t.page.getByRole("button", { name: "Change the answer to: " + asked }).click();
    await until("the first question is back", async () => await heading(t.page) === asked);
    assert.equal(await t.box.inputValue(), OWN);
    await t.box.fill("");
    await sleep(500);
    for (let n = 0; n < 2; n++) await choose(t.page, chosen);
    await until("the answers are sent", () => t.decisions()[0].status === "answered");
    assert.deepEqual(t.decisions()[0].answer.answers, chosen);
    assert.equal(chosen[asked], "Yes");
    await sleep(300);
    assert.equal(await t.box.inputValue(), "");
  },
  "a double click on Change takes back one of several answers": async t => {
    await asks(t, "fråga");
    const asked = await heading(t.page);
    await choose(t.page, {}, "first words");
    await choose(t.page, {}, "second words");
    // The first press moves the other answer's button to where the second one lands.
    // Both in the page, so that a busy computer cannot make the double click slower than one.
    const gap = await t.page.getByRole("button", { name: "Change the answer to: " + asked }).evaluate(async (el, asked) => {
      const { x, y, width, height } = el.getBoundingClientRect();
      const press = () => document.elementFromPoint(x + width / 2, y + height / 2).click();
      const start = performance.now();
      press();
      while (document.querySelector(".ask h2").textContent !== asked) await new Promise(requestAnimationFrame);
      window.under = document.elementFromPoint(x + width / 2, y + height / 2).getAttribute("aria-label");
      press();
      return performance.now() - start;
    }, asked);
    assert.match(await t.page.evaluate(() => window.under), /^Change/, "the second press is on the other answer");
    assert.ok(gap < 400, `too slow for a double click: ${gap} ms`);
    await sleep(500);
    assert.equal(await heading(t.page), asked);
    assert.equal(await t.box.inputValue(), "first words");
    assert.match(await t.page.locator(".ask .given").innerText(), /second words/);
  },
  "Change in one of several windows leaves a set that another has sent alone": async t => {
    await asks(t, "fråga");
    const chosen = {}, asked = await heading(t.page);
    await choose(t.page, chosen, OWN);
    await choose(t.page, chosen);
    // The other window has not yet heard that the last answer is given and all of them are on their way.
    const other = await second(t, () => addEventListener("storage", e => e.stopImmediatePropagation(), true));
    let release;
    const held = new Promise(resolve => (release = resolve));
    await t.page.route("**/v1/answer", async route => { await held; await route.continue(); });
    await choose(t.page, chosen);
    await other.getByRole("button", { name: "Change the answer to: " + asked }).click();
    await sleep(300);
    release();
    await until("the answers are sent", () => t.decisions()[0].status === "answered");
    await sleep(500);
    assert.deepEqual(t.decisions()[0].answer.answers, chosen);
    assert.deepEqual([await t.box.inputValue(), await boxOf(other).inputValue()], ["", ""], "the words are sent");
  },
  "the last of several answers is sent when another window gets the lock first": async t => {
    // Browsers do not grant a lock in the order windows ask for it. The other window sees the answers and gets in line.
    await t.page.evaluate(() => {
      const request = LockManager.prototype.request;
      LockManager.prototype.request = async function (name, ...rest) {
        if (name.startsWith("answer:")) await new Promise(done => setTimeout(done, 150));
        return request.call(this, name, ...rest);
      };
    });
    for (const [n, words] of [undefined, OWN].entries()) {
      await asks(t, "fråga " + n);
      const other = await second(t), chosen = {};
      for (let i = 0; i < 2; i++) await choose(t.page, chosen);
      await choose(t.page, chosen, words);
      await until("the answers are sent", () => t.decisions()[n].status === "answered");
      assert.deepEqual(t.decisions()[n].answer.answers, chosen);
      await sleep(500);
      assert.deepEqual([await t.box.inputValue(), await boxOf(other).inputValue()], ["", ""]);
      await other.close();
      await until("the turn ends", () => t.thread().state === "idle");
    }
  },
  "one of several windows says that its question was answered in another": async t => {
    await asks(t, "fråga");
    const other = await second(t);
    for (let n = 0; n < 3; n++) await choose(t.page, {});
    await other.getByText("This question was answered in another window.").waitFor();
    assert.equal(await t.page.getByText("answered in another window").count(), 0);
  },
  "random answers in several windows: what is sent is what was chosen last": async t => {
    for (const [turn, seed] of [5, 6, 7, 8, 9].entries()) {
      let state = seed * 104729;
      const random = n => (state = (state * 48271) % 2147483647, Math.floor(state / 2147483647 * n));
      random(1);
      await asks(t, "fråga " + seed);
      const pages = [t.page, await second(t), ...(seed % 2 ? [await second(t)] : [])], chosen = {}, said = [], log = [];
      const decision = () => t.decisions()[turn];
      for (let n = 0; decision().status === "open"; n++) {
        assert.ok(n < 40, "never finished " + log);
        const at = random(pages.length), page = pages[at], act = random(7);
        if (act === 6) {
          // The window is reloaded while its answer is on the way, before or after the server has it.
          await page.route("**/v1/answer", async route => { if (random(2)) await route.fetch(); });
          log.push(`${at} Yes to ${await heading(page)} and reloads`);
          await choose(page, chosen);
          await page.unroute("**/v1/answer");
          await page.reload();
          await until("the thread is back", () => page.locator("main .row.mine").count());
          await sleep(500);
          continue;
        }
        if (act === 0) {
          log.push(at + " reloads");
          await page.reload();
          await page.locator(".ask").waitFor();
          await sleep(500);
          continue;
        }
        // Words that are back in the box are answered with, as a user would.
        const words = await boxOf(page).inputValue() || (act < 3 ? `words ${seed}.${n}` : undefined);
        if (words && !said.includes(words)) said.push(words);
        const cut = act === 5;
        if (cut) await page.route("**/v1/answer", async route => { if (random(2)) await route.fetch(); await route.abort(); });
        log.push(`${at} ${words ?? "Yes"} to ${await heading(page)}${cut ? ", cut" : ""}`);
        await choose(page, chosen, words);
        await sleep(cut ? 600 : 100);
        if (cut) await page.unroute("**/v1/answer");
      }
      const { answers } = decision().answer;
      assert.deepEqual(answers, chosen, "" + log);
      await sleep(500);
      const boxes = await Promise.all(pages.map(page => boxOf(page).inputValue()));
      for (const words of said.filter(words => Object.values(answers).includes(words)))
        assert.ok(!boxes.some(text => text.split("\n").includes(words)), `sent, but shown as unsent: ${words}; ${log}`);
      for (const page of pages.slice(1)) await page.close();
      await t.box.fill("");
      await until("the turn ends", () => t.thread().state === "idle");
    }
  },
  // A permission already ignores a held key.
  "a held Enter answers one question, not those after it": async t => {
    await asks(t, "fråga");
    await t.page.locator(".ask .options button").first().focus();
    // As a keyboard repeats: after a while, then about 30 times a second.
    await t.page.keyboard.down("Enter");
    await sleep(500);
    for (let i = 0; i < 25; i++) {
      await t.page.keyboard.down("Enter");
      await sleep(33);
    }
    await t.page.keyboard.up("Enter");
    await sleep(300);
    assert.equal(t.decisions()[0].status, "open", `answered unseen: ${JSON.stringify(t.decisions()[0].answer?.answers)}`);
    assert.equal(await heading(t.page), "Delete the old page?");
  },
  "a held Enter does not send a draft as the answer to one of several questions": async t => {
    await asks(t, "fråga");
    await t.box.fill(OWN);
    await t.page.locator(".ask .options button").first().focus();
    await t.page.keyboard.down("Enter");
    for (let i = 0; i < 25; i++) {
      await t.page.keyboard.down("Enter");
      await sleep(33);
    }
    await t.page.keyboard.up("Enter");
    await t.page.keyboard.press("Enter");
    await sleep(300);
    assert.equal(await heading(t.page), "Delete the old page?");
    assert.equal(await t.box.inputValue(), OWN);
    assert.equal(t.decisions()[0].status, "open");
  },
  "Ctrl+E asks again before it archives with a later question open": async t => {
    await asks(t, "lov ett");
    await t.page.keyboard.press("Control+e");
    await t.page.getByRole("button", { name: /Archive anyway/ }).waitFor();
    // The user changes their mind, and answers.
    await t.page.getByRole("button", { name: /^Allow once/ }).click();
    await until("the first turn ends", () => t.thread().state === "idle");
    await asks(t, "lov två");
    await t.page.keyboard.press("Control+e");
    await sleep(500);
    assert.deepEqual([t.thread().archived, t.decisions()[1].status], [false, "open"], "one key press stopped the agent and archived the thread");
  },
  "a held Ctrl+E or Enter on Archive only asks": async t => {
    const { keyboard } = t.page;
    const hold = async key => { for (let i = 0; i < 4; i++) await keyboard.down(key); await keyboard.up(key); };
    for (const [n, act] of [
      async () => { await keyboard.down("Control"); await hold("e"); await keyboard.up("Control"); },
      async () => { await t.page.getByRole("button", { name: /^Archive/ }).focus(); await hold("Enter"); },
    ].entries()) {
      await asks(t, "lov " + n);
      await act();
      await t.page.getByRole("button", { name: /Archive anyway/ }).waitFor();
      await sleep(300);
      assert.deepEqual([t.thread().archived, t.decisions()[n].status], [false, "open"]);
      await t.page.getByRole("button", { name: /^Allow once/ }).click();
      await until("the turn ends", () => t.thread().state === "idle");
    }
  },
  "a search finds and marks words that go across bold and code": async t => {
    await t.box.fill("The button says **Pay** in `cart.ts` now");
    await t.box.press("Enter");
    await t.page.locator("main .row.turn").waitFor();
    await t.page.keyboard.press("Control+k");
    await t.page.keyboard.type("says pay in cart");
    await t.page.locator("nav .thread .meta", { hasText: "says Pay in cart.ts now" }).waitFor();
    await t.page.keyboard.press("Enter");
    const marked = () => t.page.evaluate(() => [...CSS.highlights.get("hit") ?? []].map(r => [r.toString(), !!r.startContainer.parentElement.closest(".answer")]));
    await until("the words are marked", async () => (await marked()).length);
    assert.deepEqual(await marked(), [["says Pay in cart", true]]);
  },
  "Ctrl+E twice archives": async t => {
    await asks(t, "lov");
    await t.page.keyboard.press("Control+e");
    await t.page.getByRole("button", { name: /Archive anyway/ }).waitFor();
    await t.page.keyboard.press("Control+e");
    await until("the thread is archived", () => t.thread().archived);
  },
};

async function run(browser, name) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-walkthrough-"));
  const cwd = path.join(home, "project"), agent = path.join(home, "agent");
  fs.mkdirSync(cwd);
  fs.writeFileSync(agent, several, { mode: 0o700 });
  const child = spawn(styrd, [], { stdio: "ignore", env: { ...process.env, HOME: home, STYR_HOME: home, STYR_PORT: "0",
    STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: /own words|held|several/.test(name) ? agent : fake, FAKE_PACE: "1", FAKE_MULTI: /several options/.test(name) ? "1" : "0" } });
  const exited = new Promise(resolve => { child.once("exit", resolve); child.once("error", resolve); });
  let context, db, api, failed;
  try {
    await until("styrd starts", () => port(home));
    const at = port(home), token = fs.readFileSync(path.join(home, "token"), "utf8").trim();
    api = (url, data) => fetch(`http://127.0.0.1:${at}/api/${url}`, { method: "POST",
      headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
    assert.equal((await api("trust", { cwd })).status, 200);
    db = new DatabaseSync(path.join(home, "styr.db"), { readOnly: true });
    const rows = table => db.prepare(`SELECT data FROM ${table} ORDER BY id`).all().map(r => JSON.parse(r.data));
    context = await browser.newContext({ viewport: { width: 1200, height: 800 } });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    await page.addInitScript(folder => { localStorage.folder = folder; }, cwd);
    const url = `${windowOrigin}/#port=${at}&token=${token}`;
    await page.goto(url);
    const box = page.locator("main .composer textarea");
    await page.getByRole("button", { name: "Choose folder" }).waitFor();
    await sleep(300);
    await cases[name]({ page, box, url, thread: () => rows("threads")[0], decisions: () => rows("items").filter(i => i.kind === "ask") });
  } catch (e) { failed = `${name}: ${e.message.split("\n")[0]}`; }
  finally {
    db?.close();
    await context?.close();
    await api?.("quit", {}).catch(() => {});
    if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
    await exited;
    fs.rmSync(home, { recursive: true, force: true });
  }
  console.log(failed ? "FAIL " + failed : "ok   " + name);
  return failed;
}

(async () => {
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  let browser;
  try {
    await new Promise(resolve => windowServer.listen(0, "127.0.0.1", resolve));
    windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
    const wanted = process.argv.slice(2);
    for (const name of wanted) assert.ok(cases[name], "Unknown case: " + name);
    for (const name of engines()) {
      browser = await launch(name);
      console.log(name, browser.version());
      const left = wanted.length ? [...wanted] : Object.keys(cases), failed = [];
      await Promise.all(Array.from({ length: 3 }, async () => {
        while (left.length) failed.push(await run(browser, left.shift()));
      }));
      assert.equal(failed.filter(Boolean).length, 0, "\n" + failed.filter(Boolean).join("\n"));
      await browser.close();
      require("./probe-result.cjs")("walkthrough", name);
    }
  } finally {
    await browser?.close();
    windowServer.closeAllConnections();
    await new Promise(resolve => windowServer.close(resolve));
  }
})().catch(e => { console.error(e.message); process.exitCode = 1; });
