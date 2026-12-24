// What must work whatever the window looks like: the built window, a real server and the pretend agent. What happened is read
// from the server and from what the agent was told, never from how the window shows it.
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { scenes } from "./scenes.mjs";
import { project, server } from "./servers.mjs";

/**
 * Where the controls are, by what they are called for someone who cannot see them. A change that gives one of them another
 * name changes it here, and nowhere else. A control that is gone is a fault in the change.
 */
const controls = page => ({
  message: page.getByRole("textbox", { name: "Message" }),
  send: page.getByRole("button", { name: "Send", exact: true }),
  start: page.getByRole("button", { name: "Start thread" }),
  stop: page.getByRole("button", { name: "Stop agent" }),
  newThread: page.getByRole("button", { name: "New thread" }),
  thread: title => page.getByRole("navigation").getByRole("button", { name: title }),
  waiting: page.getByRole("region", { name: "Waiting for you" }),
  choice: name => page.getByRole("region", { name: "Waiting for you" }).getByRole("button", { name }),
  takeBack: page.getByRole("button", { name: "Take back" }),
  interrupt: page.getByRole("button", { name: "Interrupt and send" }),
  tryAgain: page.getByRole("button", { name: "Try again" }),
  main: page.getByRole("main"),
});

const ALLOW = "Allow once", THREAD = "Allow in this thread", DENY = "Deny command", RUN = "Run plan", REJECT = "Reject plan";
/** The card ignores what comes in its first 400 ms, since that was meant for something else. */
const CALM = 500;
const DRAFT = "Half a thought, not sent yet";

const cases = {
  "a new thread is started with the first message": async t => {
    // The folder of the latest thread is suggested. Picking another needs the computer's own dialog.
    await t.open("A thread that was there before.", "idle");
    await t.see.newThread.click();
    await t.see.message.fill("Say hello to the first reader.");
    await t.see.start.click();
    const thread = await t.until("the thread", async () => (await t.threads()).find(x => x.title === "Say hello to the first reader" && x.state === "idle"));
    await t.see.main.getByText("That is done, and the tests pass.").waitFor();
    assert.equal(t.told("Say hello to the first reader."), 1, "the agent must get the message once");
    assert.equal(await t.see.message.inputValue(), "");
    assert.equal((await t.items(thread.id)).filter(i => i.kind === "user").length, 1);
  },
  "a message is sent once, with the button and with Enter": async t => {
    const id = await t.open("Start of the sending test.", "idle");
    await t.see.message.fill("Sent with the button.");
    await t.see.send.click();
    await t.until("the first reply", async () => t.told("Sent with the button.") && await t.state(id) === "idle");
    await t.see.message.fill("Sent with Enter.");
    await t.see.message.press("Enter");
    await t.until("the second reply", async () => t.told("Sent with Enter.") && await t.state(id) === "idle");
    const sent = (await t.items(id)).filter(i => i.kind === "user");
    assert.deepEqual(sent.map(i => [i.text, i.status]), [["Start of the sending test.", "read"], ["Sent with the button.", "read"], ["Sent with Enter.", "read"]]);
    assert.deepEqual([t.told("Sent with the button."), t.told("Sent with Enter.")], [1, 1]);
  },
  "a stop ends the work and nothing else": async t => {
    const other = await t.make("Go through the checkout one step at a time.", "working");
    const id = await t.open("Check every link on the site.", "tool");
    await t.see.stop.click();
    await t.until("the stop", async () => await t.state(id) === "idle");
    assert.equal((await t.items(id)).findLast(i => i.kind === "turn").result, "stopped");
    assert.equal(await t.state(other), "working");
  },
  "a waiting message can be taken back": async t => {
    const id = await t.open("Measure the start page.", "tool");
    await t.see.message.fill("Taken back again.");
    await t.see.message.press("Enter");
    await t.until("it waits", async () => (await t.items(id)).some(i => i.text === "Taken back again." && i.status === "queued"));
    await t.see.takeBack.click();
    await t.until("it is gone", async () => !(await t.items(id)).some(i => i.text === "Taken back again."));
    await t.until("it is a draft", async () => await t.see.message.inputValue() === "Taken back again.");
    await t.see.message.fill("");
  },
  "a waiting message can interrupt the work": async t => {
    const id = await t.open("Measure the start page.", "tool");
    await t.see.message.fill("Read this at once.");
    await t.see.message.press("Enter");
    await t.see.interrupt.click();
    await t.until("the agent reads it", async () => await t.state(id) === "idle" && (await t.items(id)).some(i => i.text === "Read this at once." && i.status === "read"));
  },
  "a question gets the chosen answer": async t => {
    const id = await t.open("Choose a colour for the button.", "needs_you");
    await t.press("Green");
    assert.deepEqual(await t.answer(id), { "Which colour should the button have?": "Green" });
  },
  "a question can be answered in the user's own words": async t => {
    const id = await t.open("Choose a colour for the button.", "needs_you");
    await t.see.waiting.waitFor();
    await sleep(CALM);
    await t.see.message.fill("Purple, like the logo");
    await t.see.message.press("Enter");
    assert.deepEqual(await t.answer(id), { "Which colour should the button have?": "Purple, like the logo" });
  },
  "several questions keep every answer": async t => {
    const id = await t.open("Prepare the launch.", "needs_you");
    await t.press("Sweden");
    await t.press("Finland", 0);
    await t.press("Reply", 0);
    await t.press("Monday morning");
    await t.press(/^\W*\d*\s*No$/);
    assert.deepEqual(await t.answer(id), { "Which markets should get it first?": "Sweden, Finland", "When should it be published?": "Monday morning", "Should customers be told?": "No" });
  },
  "nothing is allowed until the user says so": async t => {
    const id = await t.open("Publish the checkout to staging.", "needs_you");
    await t.see.waiting.waitFor();
    // Reading, writing and looking at another thread are not answers.
    await t.see.message.fill("Which files does it upload");
    await t.see.newThread.click();
    await t.see.thread("Publish the checkout to staging").first().click();
    await t.see.waiting.waitFor();
    await sleep(600);
    assert.equal((await t.items(id)).find(i => i.kind === "ask").status, "open");
    assert.deepEqual(t.decisions(), []);
    await t.see.message.fill("");
  },
  "a command is allowed once": async t => {
    const id = await t.open("Publish the checkout to staging.", "needs_you");
    await t.press(ALLOW);
    await t.decided(id, "allowed", ["allow"], "allow");
  },
  "a command is allowed in this thread": async t => {
    const id = await t.open("Publish the checkout to staging.", "needs_you");
    await t.press(THREAD);
    await t.decided(id, "allowed", ["allow"], "allow_thread");
  },
  "a command is denied": async t => {
    const id = await t.open("Publish the checkout to staging.", "needs_you");
    await t.press(DENY);
    await t.decided(id, "denied", ["deny"], "deny");
    await t.see.main.getByText("I left staging as it was.").waitFor();
  },
  "a plan is approved, and another is rejected": async t => {
    const yes = await t.open("Plan the move to the new payment page.", "needs_you");
    await t.press(RUN);
    await t.decided(yes, "allowed", ["allow"]);
    const no = await t.open("Plan the move to the new payment page.", "needs_you");
    await t.press(REJECT);
    await t.decided(no, "denied", ["allow", "deny"]);
  },
  "a draft stays with its thread, also when the window starts again": async t => {
    const id = await t.open("A thread with a draft.", "idle");
    await t.make("A thread beside it.", "idle");
    await t.see.message.fill(DRAFT);
    await t.see.thread("A thread beside it").click();
    await t.until("the other thread", async () => await t.see.message.inputValue() === "");
    await t.see.thread("A thread with a draft").click();
    await t.until("the draft", async () => await t.see.message.inputValue() === DRAFT);
    await t.page.reload();
    await t.until("the draft after a reload", async () => await t.see.message.inputValue() === DRAFT);
    assert.equal(t.told(DRAFT), 0, "a draft must not reach the agent");
    assert.equal((await t.items(id)).filter(i => i.kind === "user").length, 1);
  },
  "a message that could not be sent is kept, and is sent once": async t => {
    const id = await t.open("A thread that loses a message.", "idle");
    await t.page.route("**/send", route => route.abort());
    await t.see.message.fill("Lost on the way.");
    await t.see.message.press("Enter");
    await t.see.tryAgain.waitFor();
    await t.see.main.getByText("Lost on the way.").waitFor();
    assert.equal(t.told("Lost on the way."), 0);
    await t.page.unroute("**/send");
    await t.see.tryAgain.click();
    await t.until("the reply", async () => t.told("Lost on the way.") && await t.state(id) === "idle");
    assert.equal(t.told("Lost on the way."), 1);
    assert.equal((await t.items(id)).filter(i => i.text === "Lost on the way.").length, 1);
  },
  "the window finds a server that crashed and came back": async t => {
    const id = await t.open("A thread that outlives a crash.", "idle");
    const before = await t.items(id);
    await t.see.message.fill(DRAFT);
    await t.on.stop(true);
    await sleep(700);
    await t.on.start();
    await t.until("the line is back", () => t.see.send.isEnabled());
    assert.equal(await t.see.message.inputValue(), DRAFT);
    assert.deepEqual((await t.items(id)).map(i => [i.id, i.kind]), before.map(i => [i.id, i.kind]));
    await t.see.message.fill("Sent after the crash.");
    await t.see.message.press("Enter");
    await t.until("the reply", async () => t.told("Sent after the crash.") && await t.state(id) === "idle");
    assert.equal(t.told("Sent after the crash."), 1);
  },
  "work that a restart cut off can go on": async t => {
    const id = await t.open("Go through the checkout one step at a time.", "thinking");
    const threads = (await t.threads()).length;
    await t.page.goto("about:blank");
    await t.on.stop();
    await t.on.start();
    assert.equal((await t.threads()).length, threads);
    await t.show(id);
    await t.see.main.getByText("Go through the checkout one step at a time.").first().waitFor();
    assert.notEqual(await t.state(id), "working");
    await t.see.message.fill("Go on after the restart.");
    await t.see.message.press("Enter");
    await t.until("the reply", async () => t.told("Go on after the restart.") && await t.state(id) === "idle");
  },
};
export const names = Object.keys(cases);

/** Runs every case and says how each went. A picture of the window is saved for those that fail. */
export async function behaviour({ browser, programs, home, origin, pictures, say }) {
  mkdirSync(home, { recursive: true });
  const receipts = path.join(home, "receipts.txt");
  const file = path.join(home, "scenes.json");
  const quick = { kind: "text", text: "That is done, and the tests pass." };
  writeFileSync(file, JSON.stringify({ ...scenes().steps, "*": [quick] }));
  writeFileSync(receipts, "");
  const on = server({ programs, home, origin, scenes: file, env: { FAKE_RECEIPTS: receipts } });
  await on.start();
  const cwd = project(home, "web-shop");
  await on.api("POST", "trust", { cwd });
  const context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  const failed = [];
  try {
    for (const [name, run] of Object.entries(cases)) {
      const page = await context.newPage();
      page.setDefaultTimeout(8000);
      const broken = [];
      page.on("pageerror", error => broken.push(error.message));
      const lines = () => readFileSync(receipts, "utf8").split("\n").map(l => l.slice(l.indexOf(" ") + 1));
      const from = lines().length - 1;
      const t = {
        page, on, see: controls(page),
        told: text => lines().slice(from).filter(l => l === text).length,
        decisions: () => lines().slice(from).filter(l => l === "allow" || l === "deny"),
        threads: async () => (await on.api("GET", "state")).threads,
        state: async id => (await t.threads()).find(x => x.id === id)?.state,
        items: async id => (await on.api("GET", `threads/${id}`)).items,
        async until(what, get) {
          for (let i = 0; i < 160; i++) {
            const got = await get();
            if (got) return got;
            await sleep(50);
          }
          assert.fail(`never happened: ${what}`);
        },
        async make(text, state) {
          const { id } = await on.api("POST", "threads", { cwd, text, images: [], uuid: randomUUID() });
          await t.until(`"${text}" is ${state}`, async () => { const x = (await t.threads()).find(x => x.id === id); return x.state === state || x.activity?.phase === state; });
          return id;
        },
        async show(id) {
          await page.goto(origin + "/#" + new URLSearchParams({ port: on.port, token: on.token }));
          await page.evaluate(id => (localStorage.open = id), id);
          await page.reload();
          await t.see.message.waitFor();
        },
        async open(text, state) {
          const id = await t.make(text, state);
          await t.show(id);
          return id;
        },
        async press(name, wait = CALM) {
          await t.see.choice(name).first().waitFor();
          await sleep(wait);
          await t.see.choice(name).first().click();
        },
        async answer(id) {
          const ask = await t.until("the answer", async () => (await t.items(id)).find(i => i.kind === "ask" && i.status !== "open"));
          return ask.answer.answers;
        },
        async decided(id, status, told, choice) {
          await t.until("the decision", async () => (await t.items(id)).some(i => i.kind === "ask" && i.status !== "open"));
          await t.until("the agent hears it", () => t.decisions().length >= told.length);
          await t.until("the turn ends", async () => await t.state(id) === "idle");
          const ask = (await t.items(id)).find(i => i.kind === "ask");
          assert.equal(ask.status, status);
          if (choice) assert.equal(ask.answer.choice, choice);
          assert.deepEqual(t.decisions(), told, "the agent must be told once, and only what the user chose");
        },
      };
      const began = performance.now();
      try {
        await t.show("");
        await run(t);
        assert.deepEqual(broken, [], "errors in the window");
        say(`ok      ${name}`);
      } catch (error) {
        failed.push(name);
        const picture = path.join(pictures, `failed-${failed.length}.png`);
        await page.screenshot({ path: picture }).catch(() => {});
        say(`FAILED  ${name} (after ${((performance.now() - began) / 1000).toFixed(1)} s)\n        ${error.message.split("\n").slice(0, 12).join("\n        ")}\n        The window then: ${picture}`);
        // The next case needs a server, whatever this one did to it.
        await on.start();
      } finally {
        await page.close();
      }
    }
  } finally {
    await context.close();
    await on.stop();
  }
  return failed;
}
