// Dictation in the message box, and text that Windows' own dictation (Win+H) writes there.
// The first part runs a window built here with the made-up source in tests/pretend-speech.ts. No microphone is opened.
// The second part runs the ordinary window in app/dist, before anything is downloaded, when no microphone may show.
// The third runs it with a made-up program in place of whisper.cpp, and the browser's own made-up microphone, which plays a tone.
// Uses a private loopback styrd and fake_claude, with scratch data only. Needs `cargo build -p styrd`, the built app and
// playwright-core on NODE_PATH. CHROMIUM_EXE picks another Chromium than the installed Chrome. Give words to run only cases with them.
const { chromium } = require("playwright-core");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawn } = require("node:child_process");
const { pathToFileURL } = require("node:url");
const { setTimeout: sleep } = require("node:timers/promises");

const root = path.resolve(__dirname, "..");
const bin = path.resolve(process.env.CARGO_TARGET_DIR || path.join(root, "target"), "debug");
const exe = name => path.join(bin, name + (process.platform === "win32" ? ".exe" : ""));

async function until(what, get, ok = Boolean) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (ok(got)) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

/** The window with the made-up source in place of the real one, outside the checkout. */
async function buildPretend(outDir) {
  const { build } = await import(pathToFileURL(path.join(root, "app/node_modules/vite/dist/node/index.js")).href);
  await build({
    root: path.join(root, "app"), configFile: path.join(root, "app/vite.config.ts"), logLevel: "error",
    build: { outDir, emptyOutDir: true },
    plugins: [{
      name: "pretend-speech", enforce: "pre",
      resolveId: id => /\/speechSource$/.test(id) ? path.join(root, "tests/pretend-speech.ts") : undefined,
    }],
  });
}

function serve(dist) {
  const types = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css" };
  const server = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream" });
    res.end(fs.readFileSync(file));
  });
  return new Promise(done => server.listen(0, "127.0.0.1", () => done(server)));
}

/** What a test does with one page: the box, and what the made-up source says and was told. */
function handle(page, acts) {
  const t = {
    page, acts,
    box: page.locator("main .composer textarea"),
    sign: page.locator(".composer [role=status]"),
    button: page.locator(".composer button[aria-pressed]"),
    text: () => t.box.inputValue(),
    log: () => page.evaluate(() => window.speech.log),
    /** What the source hears. It is only asked to listen once no other window does. */
    say: async (what, ...args) => {
      if (what === "listening" || what === "fail") await page.waitForFunction(() => window.speech.open);
      await page.evaluate(([what, args]) => window.speech.on[what](...args), [what, args]);
    },
    shows: words => page.locator(".composer [role=status]", { hasText: words }).waitFor(),
    caret: at => t.box.evaluate((el, at) => { el.focus(); el.setSelectionRange(at, at); }, at),
    async listen() {
      await page.keyboard.press("Control+d");
      await t.say("listening");
      await t.shows("Microphone on");
    },
    go: async title => {
      await page.locator("nav").getByText(title).first().click();
      await page.locator("header h1", { hasText: title }).waitFor();
    },
    async ask(word) {
      await t.api(`threads/${t.id}/send`, { text: word, images: [], uuid: crypto.randomUUID() });
      await page.locator("main .ask").waitFor();
      await sleep(500); // The card ignores presses meant for the one before it.
    },
    settle: () => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))),
  };
  return t;
}

const cases = {
  async "the button, the sign and the words at the cursor"(t) {
    await t.box.fill("Byt på knappen");
    await t.caret(3);
    assert.equal(await t.sign.innerText().catch(() => ""), "");
    await t.button.click();
    await t.shows("Opening the microphone");
    assert.equal(await t.button.getAttribute("aria-pressed"), "true");
    await t.say("listening");
    await t.shows("Microphone on");
    await t.say("guess", "nam");
    await t.page.getByText("nam", { exact: true }).waitFor();
    assert.equal(await t.text(), "Byt på knappen", "a guess is not in the box");
    await t.say("words", "namnet");
    assert.equal(await t.text(), "Byt namnet på knappen");
    await t.say("words", "i checkout-flödet");
    assert.equal(await t.text(), "Byt namnet i checkout-flödet på knappen");
    await t.button.click();
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.shows("Microphone off");
    await t.say("done");
    await t.settle();
    assert.equal(await t.button.getAttribute("aria-pressed"), "false");
    assert.equal(await t.page.evaluate(() => document.activeElement.tagName), "TEXTAREA");
    assert.deepEqual(t.acts, [], "nothing is sent");
  },
  async "undo takes back the spoken words and keeps the draft"(t) {
    await t.box.click();
    await t.page.keyboard.type("Skrivet först");
    await t.listen();
    await t.say("words", "sedan talat");
    await t.say("done");
    assert.equal(await t.text(), "Skrivet först sedan talat");
    await t.page.keyboard.press("Control+z");
    assert.equal(await t.text(), "Skrivet först");
    // Typing is undone in steps of the browser's choosing.
    let steps = 1;
    for (; steps < 20 && await t.text(); steps++) await t.page.keyboard.press("Control+z");
    assert.equal(await t.text(), "", "the history from before is still there");
    for (; steps; steps--) await t.page.keyboard.press("Control+Shift+z");
    assert.equal(await t.text(), "Skrivet först sedan talat");
  },
  async "a selection is kept, not replaced"(t) {
    await t.box.fill("Behåll allt detta");
    await t.box.selectText();
    await t.listen();
    await t.say("words", "och mer");
    assert.equal(await t.text(), "Behåll allt detta och mer");
  },
  async "a tap turns it on until the next, and a held key only while held"(t) {
    await t.box.click();
    await t.listen();
    await sleep(500);
    assert.deepEqual(await t.log(), ["start"]);
    await t.page.keyboard.press("Control+d");
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.page.keyboard.press("Control+d");
    assert.deepEqual(await t.log(), ["start", "stop"], "a new start waits for the last words");
    await t.say("done");
    for (const release of ["d", "Control"]) {
      const n = (await t.log()).length;
      await t.page.keyboard.down("Control");
      await t.page.keyboard.down("d");
      await t.say("listening");
      await sleep(450);
      for (let i = 0; i < 3; i++) await t.page.keyboard.down("d");
      assert.deepEqual((await t.log()).slice(n), ["start"]);
      await t.page.keyboard.up(release);
      assert.deepEqual((await t.log()).slice(n), ["start", "stop"], "release of " + release);
      await t.page.keyboard.up("d");
      await t.page.keyboard.up("Control");
      await t.say("done");
    }
    assert.equal(await t.text(), "");
  },
  async "a held key whose release goes to another window closes the microphone"(t) {
    await t.box.click();
    await t.page.keyboard.down("Control");
    await t.page.keyboard.down("d");
    await t.say("listening");
    await t.page.evaluate(() => window.dispatchEvent(new Event("blur")));
    assert.deepEqual(await t.log(), ["start", "stop"]);
  },
  async "Enter ends the speaking, and only a new Enter sends"(t) {
    await t.box.click();
    await t.listen();
    await t.say("words", "Hej");
    for (let i = 0; i < 3; i++) await t.page.keyboard.down("Enter");
    await t.page.keyboard.up("Enter");
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.page.keyboard.press("Enter");
    assert.equal(await t.page.locator(".composer .send").isDisabled(), true);
    await t.say("words", "igen");
    await t.say("done");
    await sleep(500); // An Enter just after the end is still meant for the microphone.
    assert.deepEqual(t.acts, []);
    assert.equal(await t.text(), "Hej igen");
    await t.page.keyboard.press("Enter");
    await until("the message is sent", () => t.acts.length);
    assert.deepEqual(t.acts.map(([what, body]) => [what, body.text]), [["send", "Hej igen"]]);
  },
  async "Esc closes the microphone and does not stop the agent"(t) {
    await t.api(`threads/${t.id}/send`, { text: "långsamt", images: [], uuid: crypto.randomUUID() });
    await until("the agent works", async () => (await t.api("threads/" + t.id)).thread?.state ?? "working", s => s === "working");
    await t.page.locator(".foot .now, .foot").first().waitFor();
    await t.box.click();
    await t.listen();
    await t.say("guess", "nej");
    for (let i = 0; i < 4; i++) await t.page.keyboard.down("Escape");
    await t.page.keyboard.up("Escape");
    assert.deepEqual(await t.log(), ["start", "cancel"]);
    await t.say("words", "nej");
    await sleep(300);
    assert.equal(await t.text(), "");
    assert.deepEqual(t.acts, []);
  },
  ...Object.fromEntries([["permission", "lov"], ["question", "fråga"], ["plan", "plan"]].map(([what, word]) => [
    `a ${what} that appears while speaking is not answered`, async t => {
      await t.box.click();
      await t.page.keyboard.down("Control");
      await t.page.keyboard.down("d");
      await t.say("listening");
      await t.api(`threads/${t.id}/send`, { text: word, images: [], uuid: crypto.randomUUID() });
      await t.page.locator("main .ask").waitFor();
      await sleep(500); // The card ignores presses meant for the one before it.
      for (let i = 0; i < 3; i++) await t.page.keyboard.down("d");
      await t.say("words", "1");
      await t.page.keyboard.up("d");
      await t.page.keyboard.up("Control");
      await t.say("words", "ja, allow once");
      await t.say("done");
      assert.equal(await t.text(), "1 ja, allow once");
      // The key again, with the focus on an answer.
      await t.page.locator("main .ask button").first().focus();
      await t.page.keyboard.press("Control+d");
      await t.say("listening");
      await t.say("words", "yes\n");
      assert.equal(await t.page.evaluate(() => !!document.activeElement.closest(".ask")), true, "the focus stays");
      // Enter meant for the microphone.
      await t.box.focus();
      await t.page.keyboard.press("Enter");
      await t.say("done");
      await sleep(300);
      assert.deepEqual(t.acts, []);
      const open = (await t.api("threads/" + t.id)).items.filter(i => i.kind === "ask");
      assert.deepEqual(open.map(i => i.status), ["open"]);
      assert.equal(await t.text(), "1 ja, allow once yes");
    },
  ])),
  async "switching thread closes the microphone, and late words go to the thread they were said in"(t) {
    const other = await t.thread("Annan tråd");
    await t.box.fill("före efter");
    await t.caret(4);
    await t.listen();
    await t.page.locator("nav").getByText("Annan tråd").first().click();
    await t.page.locator("header h1", { hasText: "Annan tråd" }).waitFor();
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.say("words", "mitt i");
    assert.equal(await t.text(), "");
    await t.box.fill("eget");
    await t.say("words", "två");
    await t.say("done");
    assert.equal(await t.text(), "eget");
    await t.page.evaluate(id => { localStorage.open = id; }, t.id);
    await t.page.locator("nav").getByText(t.title).first().click();
    await t.page.locator("header h1", { hasText: t.title }).waitFor();
    assert.equal(await t.text(), "före mitt i två efter");
    assert.ok(other);
    assert.deepEqual(t.acts, []);
  },
  async "back in the thread before the last words come, they go to its box"(t) {
    await t.thread("Annan tråd");
    await t.box.fill("A");
    await t.listen();
    await t.page.locator("nav").getByText("Annan tråd").first().click();
    await t.page.locator("header h1", { hasText: "Annan tråd" }).waitFor();
    await t.page.locator("nav").getByText(t.title).first().click();
    await t.page.locator("header h1", { hasText: t.title }).waitFor();
    await t.say("words", "B");
    assert.equal(await t.text(), "A B");
  },
  async "closing the window closes the microphone and saves what could be read"(t) {
    await t.box.fill("Sagt:");
    await t.listen();
    await t.say("words", "ett");
    await t.say("guess", "två");
    // The page is gone after this, so what it did on its way out is kept beside it.
    await t.page.evaluate(() => addEventListener("pagehide", () => { sessionStorage.gone = JSON.stringify([window.speech.log, window.speech.open]); }));
    await t.page.reload();
    await t.box.waitFor();
    assert.equal(await t.page.evaluate(() => sessionStorage.gone), JSON.stringify([["start", "cancel"], false]));
    assert.equal(await until("the draft", t.text), "Sagt: ett två");
    assert.deepEqual(await t.log(), [], "it does not start by itself");
  },
  async "a hidden window closes the microphone"(t) {
    await t.listen();
    await t.page.evaluate(() => {
      Object.defineProperty(document, "hidden", { value: true, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
    });
    assert.deepEqual(await t.log(), ["start", "stop"]);
  },
  async "of two windows only the last one listens, and words stay in the window they were said in"(t) {
    const b = await t.window();
    await t.box.fill("");
    await t.listen();
    await b.page.bringToFront();
    await b.listen();
    await until("the first lets go", t.log, l => l.length === 2);
    assert.deepEqual(await t.log(), ["start", "stop"]);
    assert.deepEqual(await b.log(), ["start"]);
    await b.say("words", "andra");
    assert.equal(await b.text(), "andra");
    assert.equal(await t.text(), "");
    assert.deepEqual([...t.acts, ...b.acts], []);
  },
  async "what goes wrong is said, keeps the words, and can be tried again"(t) {
    await t.box.fill("Kvar");
    for (const [why, words] of [["failed", "Dictation stopped working"], ["no-microphone", "No microphone found"], ["refused", "not allowed"]]) {
      await t.page.keyboard.press("Control+d");
      await t.say("fail", why);
      await t.shows(words);
      assert.equal(await t.button.getAttribute("aria-pressed"), "false");
      assert.equal(await t.text(), "Kvar");
      assert.equal(await t.page.locator(".composer .send").isEnabled(), true);
    }
    await t.page.getByRole("button", { name: "Dismiss" }).click();
    await t.settle();
    assert.equal(await t.sign.count() && await t.sign.innerText(), "");
  },
  async "words wait while the user writes in another field"(t) {
    await t.listen();
    await t.page.locator("header button.title").click();
    await t.page.keyboard.type("Nytt namn");
    await t.say("words", "till rutan");
    await t.say("done");
    await t.shows("Go back to the message box");
    assert.equal(await t.page.locator("header input.title").inputValue(), "Nytt namn");
    assert.equal(await t.text(), "");
    await t.box.click();
    await until("the words", t.text, x => x === "till rutan");
  },
  async "words wait for a composition to end"(t) {
    await t.box.click();
    await t.listen();
    const cdp = await t.page.context().newCDPSession(t.page);
    await cdp.send("Input.imeSetComposition", { text: "ni", selectionStart: 2, selectionEnd: 2 });
    await t.say("words", "talat");
    assert.equal(await t.text(), "ni");
    await cdp.send("Input.insertText", { text: "你" });
    await until("the words", t.text, x => x === "你 talat");
  },
  async "the list over the chat closes the microphone in a narrow window"(t) {
    await t.page.setViewportSize({ width: 420, height: 700 });
    await t.box.click();
    await t.listen();
    await t.page.locator(".switch button").click();
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.say("words", "sent");
    await t.say("done");
    await t.page.keyboard.press("Control+d");
    assert.deepEqual(await t.log(), ["start", "stop"], "no microphone the user cannot see");
    await t.page.locator(".switch button").click();
    await until("the words", t.text, x => x === "sent");
  },
  async "a first message can be spoken, and is not sent"(t) {
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    await t.listen();
    await t.say("words", "Ny uppgift");
    await t.say("done");
    assert.equal(await t.text(), "Ny uppgift");
    await sleep(200);
    assert.deepEqual(t.acts, []);
  },
  // Faults found in review. Each one fails until it is fixed.
  async "red: Enter meant for the microphone does not approve a marked permission in a thread the user came back to"(t) {
    await t.thread("Annan tråd");
    await t.ask("lov");
    await t.go("Annan tråd");
    await t.go(t.title);
    await t.page.locator("main .ask").waitFor();
    await sleep(500);
    await t.box.focus();
    await t.page.keyboard.press("1");
    await t.listen();
    await t.page.keyboard.press("Enter");
    await sleep(300);
    assert.deepEqual(t.acts, []);
    assert.deepEqual(await t.log(), ["start", "stop"]);
  },
  async "red: Enter does not answer from a button while the sign says that Enter stops the microphone"(t) {
    await t.ask("lov");
    await t.box.focus();
    for (let i = 0; i < 20 && !await t.page.evaluate(() => !!document.activeElement.closest(".ask footer")); i++) await t.page.keyboard.press("Shift+Tab");
    await t.listen();
    await t.page.getByText("Enter to stop").waitFor();
    await t.page.keyboard.press("Enter");
    await sleep(300);
    assert.deepEqual(t.acts, []);
    assert.deepEqual(await t.log(), ["start", "stop"]);
  },
  ...Object.fromEntries([false, true].map(speech => [`${speech ? "red: words" : "control: no words"} between a decision and Enter on Interrupt and send do not count as choosing it again`, async t => {
    await t.api(`threads/${t.id}/send`, { text: "shared tool: +echo hi;@decide;?echo hi", images: [], uuid: crypto.randomUUID() });
    await until("the agent works", async () => (await t.api("threads/" + t.id)).items.some(i => i.kind === "tool"));
    await t.api(`threads/${t.id}/send`, { text: "Alpha", images: [], uuid: crypto.randomUUID() });
    const button = t.page.getByRole("button", { name: "Interrupt and send" });
    await button.waitFor();
    await t.listen();
    const reached = () => button.evaluate(el => el === document.activeElement);
    for (let i = 0; i < 40 && !await reached(); i++) await t.page.keyboard.press("Shift+Tab");
    assert.ok(await reached());
    fs.writeFileSync(path.join(t.cwd, "decide"), "");
    await t.page.locator("main .ask").waitFor();
    await sleep(500);
    if (speech) await t.say("words", "hej");
    assert.ok(await reached());
    await t.page.keyboard.press("Enter");
    await sleep(300);
    assert.deepEqual(t.acts, []);
    const asks = (await t.api("threads/" + t.id)).items.filter(i => i.kind === "ask");
    assert.deepEqual(asks.map(i => i.status), ["open"]);
  }])),
  async "red: late words are not lost when the user is back in the thread but writes in another field"(t) {
    await t.thread("Annan tråd");
    await t.box.fill("A");
    await t.listen();
    await t.go("Annan tråd");
    await t.go(t.title);
    await t.page.keyboard.press("Control+k");
    await t.say("words", "B");
    await t.say("done");
    await t.box.click();
    await until("the words", t.text, x => x === "A B");
  },
  async "red: a message is held back until the last words come, also after a visit to another thread"(t) {
    await t.thread("Annan tråd");
    await t.box.fill("Ta bort mappen");
    await t.listen();
    await t.go("Annan tråd");
    await t.go(t.title);
    await t.box.focus();
    await t.page.keyboard.press("Enter");
    await sleep(300);
    await t.say("words", "men inte bilderna");
    await t.say("done");
    assert.deepEqual(t.acts, []);
    assert.equal(await t.text(), "Ta bort mappen men inte bilderna");
  },
  ...Object.fromEntries([["the last words land", ["words", "slut"], ["done"]], ["dictation fails", ["fail", "failed"]]].map(([why, ...events]) => [
    `red: Esc pressed just as ${why} does not stop the agent`, async t => {
      await t.api(`threads/${t.id}/send`, { text: "långsamt", images: [], uuid: crypto.randomUUID() });
      await t.page.getByRole("button", { name: "Stop agent" }).waitFor();
      await t.box.click();
      await t.listen();
      if (events.length > 1) await t.page.keyboard.press("Enter");
      for (const e of events) await t.say(...e);
      await t.page.keyboard.press("Escape");
      await sleep(300);
      assert.deepEqual(t.acts, []);
    },
  ])),
  ...Object.fromEntries([["ends by itself", ["done"]], ["fails", ["fail", "failed"]]].map(([why, event]) => [
    `red: Enter pressed just as dictation ${why} does not send half a message`, async t => {
      await t.box.click();
      await t.listen();
      await t.say("words", "Ta bort mappen");
      await t.say("guess", "men inte");
      await t.say(...event);
      await t.page.keyboard.press("Enter");
      await sleep(300);
      assert.deepEqual(t.acts, []);
    },
  ])),
  async "red: Enter held on the button does not throw the last words away or start again"(t) {
    await t.listen();
    await t.button.focus();
    for (let i = 0; i < 3; i++) await t.page.keyboard.down("Enter");
    await t.page.keyboard.up("Enter");
    assert.deepEqual(await t.log(), ["start", "stop"]);
  },
  async "words wait while text is selected in the conversation"(t) {
    await t.listen();
    const selected = () => t.page.evaluate(() => getSelection().toString());
    await t.page.locator("main .talk").getByText(t.title).first().selectText();
    await t.page.evaluate(() => document.activeElement.blur());
    const before = await selected();
    assert.ok(before);
    await t.say("words", "hej");
    await t.settle();
    assert.equal(await selected(), before);
    assert.equal(await t.text(), "");
    await t.page.evaluate(() => getSelection().removeAllRanges());
    await until("the words", t.text, x => x === "hej");
  },
  async "a microphone waits until the one in another window has closed, and Esc takes the wish back"(t) {
    const b = await t.window();
    // Another window that is slow to let go.
    await t.page.evaluate(() => new Promise(got => navigator.locks.request("styr-dictation", () => (got(), new Promise(done => { window.letGo = done; })))));
    await b.page.bringToFront();
    await b.page.keyboard.press("Control+d");
    await b.shows("Opening the microphone");
    await sleep(200);
    assert.deepEqual(await b.log(), []);
    await b.page.keyboard.press("Escape");
    await b.page.keyboard.press("Control+d");
    await t.page.evaluate(() => window.letGo());
    await b.say("listening");
    await b.shows("Microphone on");
    assert.deepEqual(await b.log(), ["start"]);
  },
  async "words said right after starting a thread follow the text the user wrote then"(t) {
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    // Making a separate copy, or a busy computer.
    await t.page.route("**/api/threads", async r => { if (r.request().method() === "POST") await sleep(1500); await r.continue(); });
    await t.box.fill("Första uppgiften " + crypto.randomUUID());
    await t.page.locator(".composer .send:enabled").waitFor();
    await t.page.keyboard.press("Enter");
    await until("sent", async () => (await t.text()) === "");
    await t.box.focus();
    await t.page.keyboard.type("Skrivet");
    await t.listen();
    await t.say("words", "sagt");
    await t.page.locator("header h1", { hasText: "Första uppgiften" }).waitFor();
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.say("words", "sist");
    await t.say("done");
    await sleep(300);
    const inThread = await t.text();
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    const inNew = await t.text();
    assert.deepEqual({ inThread, inNew }, { inThread: "Skrivet sagt sist", inNew: "" });
  },
  async "a message is held back after the first one opened its thread while words were coming"(t) {
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    await t.page.route("**/api/threads", async r => { if (r.request().method() === "POST") await sleep(1500); await r.continue(); });
    await t.box.fill("Första uppgiften " + crypto.randomUUID());
    await t.page.locator(".composer .send:enabled").waitFor();
    await t.page.keyboard.press("Enter");
    await until("sent", async () => (await t.text()) === "");
    await t.box.focus();
    await t.listen();
    await t.say("words", "Ta bort mappen");
    await t.page.locator("header h1", { hasText: "Första uppgiften" }).waitFor();
    await until("draft moved", async () => (await t.text()) === "Ta bort mappen");
    t.acts.length = 0;
    await sleep(500);
    await t.box.focus();
    await t.page.keyboard.press("Enter");
    await sleep(400);
    await t.say("words", "men inte bilderna");
    assert.deepEqual(t.acts.map(([w, b]) => [w, b.text]), [], "half a message was sent");
  },
  async "words said before the user opens the new thread from the list stay under New thread, and its microphone closes"(t) {
    const other = await t.thread("Annan tråd");
    assert.ok(other);
    const title = "Första " + crypto.randomUUID().slice(0, 8);
    let release;
    const held = new Promise(done => { release = done; });
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    // The thread is in the list before its first message is confirmed.
    await t.page.route("**/api/threads", async r => {
      if (r.request().method() !== "POST") return r.continue();
      const response = await r.fetch();
      await held;
      await r.fulfill({ response });
    });
    await t.box.fill(title);
    await t.page.locator(".composer .send:enabled").waitFor();
    await t.page.keyboard.press("Enter");
    await until("sent", async () => (await t.text()) === "");
    await t.box.focus();
    await t.page.keyboard.type("Skrivet");
    await t.listen();
    await t.go(title);
    release();
    await t.page.getByText("Your next draft was saved separately under New thread.").waitFor();
    await t.say("words", "sist");
    await t.say("done");
    assert.equal(await t.text(), "");
    await sleep(500);
    await t.box.focus();
    await t.listen();
    await t.say("words", "här");
    await t.go("Annan tråd");
    assert.equal(await t.page.evaluate(() => window.speech.open), false, "the microphone closes with the thread");
    await t.say("done");
    await t.go(title);
    assert.equal(await t.text(), "här");
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    assert.equal(await t.text(), "Skrivet sist");
  },
  async "last words go to the new thread also when nothing was written before it opened"(t) {
    await t.page.keyboard.press("Control+n");
    await t.page.getByText("New thread in").waitFor();
    await t.page.route("**/api/threads", async r => { if (r.request().method() === "POST") await sleep(1500); await r.continue(); });
    await t.box.fill("Första uppgiften " + crypto.randomUUID());
    await t.page.locator(".composer .send:enabled").waitFor();
    await t.page.keyboard.press("Enter");
    await until("sent", async () => (await t.text()) === "");
    await t.box.focus();
    await t.listen();
    await t.page.locator("header h1", { hasText: "Första uppgiften" }).waitFor();
    assert.deepEqual(await t.log(), ["start", "stop"]);
    await t.say("words", "allt");
    await t.say("done");
    assert.equal(await t.text(), "allt");
  },
};

// Win+H writes through the system's text input, so the page sees text and compositions but no key presses.
const plain = {
  async "there is no microphone before the download, and nothing is downloaded unasked"(t) {
    await t.box.fill("Kvar");
    assert.equal(await t.button.count(), 0);
    assert.equal(await t.sign.count(), 0);
    await t.page.keyboard.press("Control+d");
    assert.equal(await t.text(), "Kvar");
    assert.equal(await t.page.evaluate(() => "speech" in window), false);
    const { state } = await t.api("dictation");
    await t.page.keyboard.press("Control+n");
    const get = t.page.getByRole("button", { name: /^Download dictation, \d+ MB from github.com and huggingface.co$/ });
    if (state === "absent") await get.waitFor();
    else assert.equal(await get.count(), 0);
    assert.equal((await t.api("dictation")).state, state);
  },
  async "text without key presses goes in at the cursor, is saved, and can be undone"(t) {
    await t.box.click();
    await t.page.keyboard.type("Byt på knappen");
    await t.caret(4);
    await t.page.keyboard.insertText("namnet ");
    assert.equal(await t.text(), "Byt namnet på knappen");
    await t.page.keyboard.insertText("i flödet\n");
    assert.equal(await t.text(), "Byt namnet i flödet\npå knappen");
    await sleep(200);
    assert.deepEqual(t.acts, [], "a new line does not send");
    await t.page.keyboard.press("Control+z");
    assert.match(await t.text(), /^Byt .*på knappen$/);
    const kept = await t.text();
    await t.page.reload();
    assert.equal(await until("the draft", t.text), kept);
  },
  async "a phrase that is rewritten while it is spoken ends up once"(t) {
    await t.box.fill("Först. ");
    await t.caret(7);
    const cdp = await t.page.context().newCDPSession(t.page);
    for (const text of ["byt", "byt namn", "byt namn på"]) {
      await cdp.send("Input.imeSetComposition", { text, selectionStart: text.length, selectionEnd: text.length });
      await t.settle();
    }
    assert.equal(await t.text(), "Först. byt namn på");
    await cdp.send("Input.insertText", { text: "Byt namn på knappen." });
    assert.equal(await t.text(), "Först. Byt namn på knappen.");
    assert.equal(await t.page.locator(".composer .send").isEnabled(), true);
    assert.deepEqual(t.acts, []);
  },
  async "text without key presses does not answer a question or permission"(t) {
    for (const word of ["fråga", "lov"]) {
      await t.api(`threads/${t.id}/send`, { text: word, images: [], uuid: crypto.randomUUID() });
      await t.page.locator("main .ask").waitFor();
      await sleep(500);
      await t.box.click();
      await t.page.keyboard.insertText("1");
      await t.page.keyboard.insertText(" ja\n");
      // Some programs send each letter as a key press without a physical key.
      await t.box.fill("");
      const cdp = await t.page.context().newCDPSession(t.page);
      await cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: "1", code: "", text: "1" });
      await cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: "1", code: "" });
      await sleep(300);
      const open = (await t.api("threads/" + t.id)).items.filter(i => i.kind === "ask" && i.status === "open");
      assert.equal(open.length, 1, word);
      assert.deepEqual(t.acts, []);
      await t.api(`threads/${t.id}/v1/answer`, { request: open[0].request, choice: "deny" });
      await t.page.locator("main .ask").waitFor({ state: "detached" });
    }
  },
};

/** A second of tone and two of silence, over and over. */
function tone(file) {
  const rate = 16000, sound = Buffer.alloc(44 + rate * 3 * 2);
  sound.write("RIFF", 0); sound.writeUInt32LE(sound.length - 8, 4); sound.write("WAVEfmt ", 8); sound.writeUInt32LE(16, 16);
  sound.writeUInt16LE(1, 20); sound.writeUInt16LE(1, 22); sound.writeUInt32LE(rate, 24); sound.writeUInt32LE(rate * 2, 28);
  sound.writeUInt16LE(2, 32); sound.writeUInt16LE(16, 34); sound.write("data", 36); sound.writeUInt32LE(sound.length - 44, 40);
  for (let i = 0; i < rate; i++) sound.writeInt16LE(Math.round(9000 * Math.sin(i * 0.2)), 44 + i * 2);
  fs.writeFileSync(file, sound);
}

const local = {
  async "speech becomes words that can be changed, and the microphone closes at once"(t) {
    await t.page.evaluate(() => {
      const ask = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
      navigator.mediaDevices.getUserMedia = async what => { const got = await ask(what); window.track = got.getTracks()[0]; return got; };
    });
    const hosts = new Set();
    t.page.on("request", r => hosts.add(new URL(r.url()).hostname));
    await t.box.click();
    await t.button.waitFor();
    await t.page.keyboard.press("Control+d");
    await t.shows("Microphone on");
    await until("the words", t.text, x => x === "Byt namn");
    assert.equal(await t.page.evaluate(() => window.track.readyState), "live");
    await t.page.keyboard.press("Enter");
    assert.equal(await t.page.evaluate(() => window.track.readyState), "ended");
    await until("the last words", () => t.page.locator(".composer .send").isEnabled());
    await t.box.press("End");
    await t.page.keyboard.type(" nu");
    assert.match(await t.text(), /^Byt namn( Byt namn)* nu$/);
    assert.deepEqual(t.acts, []);
    assert.deepEqual([...hosts], ["127.0.0.1"], "no sound goes anywhere else");
  },
  async "a program that fails is said, and the words stay"(t) {
    await t.box.fill("Kvar");
    await t.button.waitFor();
    fs.writeFileSync(path.join(t.data, "bad"), "");
    await t.page.keyboard.press("Control+d");
    await t.shows("Dictation stopped working");
    fs.unlinkSync(path.join(t.data, "bad"));
    assert.equal(await t.text(), "Kvar");
  },
  async "an unplugged microphone is said once the last words are in"(t) {
    await t.page.evaluate(() => {
      const ask = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
      navigator.mediaDevices.getUserMedia = async what => { const got = await ask(what); window.track = got.getTracks()[0]; return got; };
    });
    await t.box.click();
    await t.button.waitFor();
    await t.page.keyboard.press("Control+d");
    await until("the words", t.text);
    await t.page.evaluate(() => window.track.dispatchEvent(new Event("ended")));
    await t.shows("No microphone found");
    assert.match(await t.text(), /^Byt namn/);
  },
  async "refused: a microphone the user says no to is said"(t) {
    await t.box.click();
    await t.button.waitFor();
    await t.page.keyboard.press("Control+d");
    await t.shows("not allowed to use the microphone");
  },
};

(async () => {
  const dist = path.resolve(process.env.APP_DIST || path.join(root, "app/dist"));
  assert.ok(fs.existsSync(path.join(dist, "index.html")), "Build the app first.");
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-dictation-"));
  const servers = [];
  let browser;
  /** One styrd per window build, since it lets in one page address. */
  async function set(name, dist, cases, own) {
    const site = await serve(dist);
    const windowOrigin = "http://127.0.0.1:" + site.address().port;
    const data = path.join(home, name);
    fs.mkdirSync(data);
    // The made-up program, and the file that makes it fail.
    const program = path.join(data, "whisper");
    if (own) fs.writeFileSync(program, `#!/bin/sh\ncat > /dev/null\n[ -e '${data}/bad' ] && exit 1\necho ' Byt namn'\n`, { mode: 0o755 });
    const child = spawn(exe("styrd"), [], { stdio: "ignore", windowsHide: true, env: { ...process.env, HOME: data, USERPROFILE: data,
      STYR_HOME: data, STYR_PORT: "0", STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: exe("fake_claude"), FAKE_PACE: "1", ...(own ? { STYR_WHISPER: program } : {}) } });
    const exited = new Promise((resolve, reject) => { child.once("exit", resolve); child.once("error", reject); });
    exited.catch(() => {});
    const server = { site, child, exited };
    servers.push(server);
    await until("styrd starts", () => fs.existsSync(path.join(data, "port")));
    const read = file => fs.readFileSync(path.join(data, file), "utf8").trim();
    const origin = "http://127.0.0.1:" + read("port"), token = read("token");
    const api = server.api = async (url, body) => {
      const r = await fetch(origin + "/api/" + url, { method: body ? "POST" : "GET",
        headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(body) });
      assert.equal(r.status, 200, url.replace(/[0-9a-f-]{20,}/g, "id"));
      return r.json();
    };
    async function run(name) {
      const errors = [];
      const context = await browser.newContext({ viewport: { width: 1000, height: 700 } });
      if (own && !name.startsWith("refused")) await context.grantPermissions(["microphone"]);
      try {
        const cwd = fs.mkdtempSync(path.join(data, "project-"));
        await api("trust", { cwd });
        const thread = async text => {
          const { id } = await api("threads", { cwd, text, images: [], uuid: crypto.randomUUID() });
          await until("the first turn", async () => (await api("threads/" + id)).items, all => all.some(i => i.kind === "turn" || i.kind === "end" || i.kind === "text"));
          return id;
        };
        const title = "Tråd " + crypto.randomUUID().slice(0, 8);
        const id = await thread(title);
        await context.addInitScript(id => { localStorage.open ??= id; }, id);
        const window = async () => {
          const page = await context.newPage();
          page.setDefaultTimeout(8000);
          const acts = [];
          page.on("pageerror", e => errors.push(e.message));
          page.on("request", r => {
            const what = new URL(r.url()).pathname.match(/\/(send|answer|stop|threads)$/)?.[1];
            if (what && r.method() === "POST") acts.push([what, r.postDataJSON()]);
          });
          await page.goto(`${windowOrigin}/#port=${new URL(origin).port}&token=${token}`);
          const t = handle(page, acts);
          await page.locator("header h1", { hasText: title }).waitFor();
          await page.locator("main .talk:not([inert])").waitFor();
          return t;
        };
        const t = await window();
        await cases[name](Object.assign(t, { api, data, cwd, id, title, thread, window }));
        assert.deepEqual(errors, [], "no errors in the page");
        console.log("ok  ", name);
      } catch (e) {
        console.log("FAIL", name);
        return [`${name}: ${e.message}`];
      } finally { await context.close(); }
      return [];
    }
    const left = Object.keys(cases).filter(name => process.argv.slice(2).every(word => name.includes(word))), failed = [];
    await Promise.all(Array.from({ length: own ? 1 : 4 }, async () => { while (left.length) failed.push(...await run(left.shift())); }));
    return failed;
  }
  let failed;
  try {
    for (const file of fs.readdirSync(path.join(dist, "assets")).filter(f => f.endsWith(".js"))) {
      assert.doesNotMatch(fs.readFileSync(path.join(dist, "assets", file), "utf8"), /window,\s*\{\s*speech/, "the made-up source is not shipped");
    }
    const pretend = path.join(home, "dist");
    await buildPretend(pretend);
    tone(path.join(home, "tone.wav"));
    const args = ["--use-fake-device-for-media-stream", `--use-file-for-fake-audio-capture=${path.join(home, "tone.wav")}`];
    browser = await chromium.launch({ args, ...(process.env.CHROMIUM_EXE ? { executablePath: process.env.CHROMIUM_EXE } : { channel: "chrome" }) });
    console.log("Chrome", browser.version());
    failed = [...await set("speech", pretend, cases), ...await set("plain", dist, plain),
      // The made-up program is a shell script.
      ...(process.platform === "win32" ? [] : await set("local", dist, local, true))];
  } finally {
    await browser?.close();
    for (const { site, child, exited, api } of servers) {
      if (api) await api("quit", {}).catch(() => {});
      if (await Promise.race([exited, sleep(5000, "timeout")]) === "timeout") child.kill();
      await exited;
      site.closeAllConnections();
      await new Promise(done => site.close(done));
    }
    fs.rmSync(home, { recursive: true, force: true });
  }
  assert.equal(failed.length, 0, "\n" + failed.join("\n"));
  require("./probe-result.cjs")("dictation", "chrome");
})().catch(e => { console.error(e.message); process.exitCode = 1; });
