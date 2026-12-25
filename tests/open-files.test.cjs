// Looks at files an agent named, as a user does. Runs the built window in Chrome against a private loopback styrd and
// fake_claude, with scratch data only. Name cases to run only those. With STYR_SHOTS set to a folder, pictures of the window go there.
// Needs `cargo build -p styrd`, the built app, and playwright-core or playwright on NODE_PATH. STYR_TEST_CHROME is a Chrome of your own.
const { chromium } = (() => { try { return require("playwright-core"); } catch { return require("playwright"); } })();
const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const zlib = require("node:zlib");
const { spawn } = require("node:child_process");
const { setTimeout: sleep } = require("node:timers/promises");

const debug = path.resolve(process.env.CARGO_TARGET_DIR || "target", "debug");
const dist = path.resolve("app/dist");
let windowOrigin;

async function until(what, get) {
  for (let i = 0; i < 160; i++) {
    const got = await get();
    if (got) return got;
    await sleep(50);
  }
  throw Error(`Timed out: ${what}`);
}

/** A real picture: 400 by 200, half blue. */
function png() {
  const chunk = (type, data) => {
    const body = Buffer.concat([Buffer.from(type), data]), out = Buffer.alloc(body.length + 8);
    out.writeUInt32BE(data.length); body.copy(out, 4); out.writeUInt32BE(zlib.crc32(body), body.length + 4);
    return out;
  };
  const head = Buffer.alloc(13); head.writeUInt32BE(400); head.writeUInt32BE(200, 4); head[8] = 8; head[9] = 2;
  const row = Buffer.concat([Buffer.from([0]), ...Array.from({ length: 400 }, (_, x) => Buffer.from(x < 200 ? [90, 140, 220] : [230, 230, 230]))]);
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head), chunk("IDAT", zlib.deflateSync(Buffer.concat(Array(200).fill(row)))), chunk("IEND", Buffer.alloc(0))]);
}

const link = (t, text) => t.page.locator(".answer .named", { hasText: text });
const view = t => t.page.locator("dialog[aria-labelledby=file-name]");
const focused = locator => locator.evaluate(el => el === document.activeElement);

const cases = {
  "a written file opens from the reply and from the step, with the keyboard only": async t => {
    await t.say("write file docs/plan.md");
    const names = t.page.locator(".answer .named");
    await names.nth(1).waitFor();
    // Only what is there. The reply also names a file that is not.
    assert.deepEqual(await names.allInnerTexts(), ["docs/plan.md", "docs/plan.md:3"]);
    await t.box.focus();
    for (let i = 0; i < 30 && !await focused(names.first()); i++) await t.page.keyboard.press("Shift+Tab");
    assert.ok(await focused(names.first()), "Shift+Tab gets to the name");
    await t.page.keyboard.press("Enter");
    await view(t).locator("strong", { hasText: "this" }).waitFor();
    assert.equal(await view(t).locator("h1, h2").first().innerText(), "plan.md");
    await t.shot("markdown");
    // Tab stays in the view.
    for (let i = 0; i < 6; i++) await t.page.keyboard.press("Tab");
    assert.ok(await t.page.evaluate(() => !document.activeElement.closest(".app")));
    await t.page.keyboard.press("Escape");
    await view(t).waitFor({ state: "hidden" });
    assert.ok(await focused(names.first()), "focus goes back to the name");

    // A name with a line opens the source there.
    await names.nth(1).press("Enter");
    await view(t).locator(".here").waitFor();
    assert.match(await view(t).locator(".text").innerText(), /First \*\*this\*\*/);
    await t.page.keyboard.press("Escape");

    const step = t.page.getByRole("button", { name: "Open plan.md" });
    if (!await step.count()) await t.page.locator(".tools .sum, .tools .line").first().click();
    await step.click();
    await view(t).locator("strong").waitFor();
    assert.doesNotMatch(await view(t).locator("header").innerText(), /after the agent/);
    await view(t).getByRole("button", { name: "Close" }).click();
    assert.ok(await focused(step));
  },
  "a line far down is shown and marked": async t => {
    t.write("src/main.rs", Array.from({ length: 3000 }, (_, i) => `let line_${i + 1} = ${"x".repeat(i % 90)};`).join("\n") + "\n");
    await t.say("Look at src/main.rs:2042 and src/main.rs:9999");
    await link(t, "2042").click();
    const here = view(t).locator(".here");
    await here.waitFor();
    const seen = await here.evaluate(el => {
      const [mark, body] = [el.getBoundingClientRect(), el.closest(".body").getBoundingClientRect()];
      const text = el.parentElement.querySelector(".text").firstChild, at = text.data.indexOf("line_2042 ");
      const range = new Range(); range.setStart(text, at); range.setEnd(text, at + 4);
      const word = range.getBoundingClientRect();
      return mark.top >= body.top && mark.bottom <= body.bottom && word.top >= mark.top - 1 && word.bottom <= mark.bottom + 1;
    });
    assert.ok(seen, "the mark is on the screen, on the right line");
    await t.shot("code");
    // The keys scroll the file and not the thread behind it.
    const top = () => view(t).locator(".body").evaluate(el => el.scrollTop);
    const before = await top();
    await t.page.keyboard.press("PageDown");
    await until("the file scrolls", async () => await top() > before);
    await t.page.keyboard.press("Escape");
    await link(t, "9999").click();
    await view(t).getByText("Line 9999 is not in this file.").waitFor();
  },
  "nothing in a page or a drawing runs": async t => {
    const bad = "<script>window.hacked=1</script><img src=x onerror='window.hacked=1'><svg onload='window.hacked=1'></svg><iframe srcdoc='<script>parent.hacked=1</script>'></iframe><svg><image href='https://example.invalid/x.png'/></svg>";
    t.write("page.html", bad);
    t.write("logo.svg", `<svg xmlns="http://www.w3.org/2000/svg" onload="window.hacked=1"><script>window.hacked=1</script></svg>`);
    t.write("notes.md", `# Notes\n\n${bad}\n\n[go](javascript:window.hacked=1) [other](page.html)\n\n<a href="#" class="btn" style="position:fixed">x</a>\n`);
    t.write("fake.png", bad);
    await t.say("See page.html, logo.svg, notes.md and fake.png");
    for (const name of ["page.html", "logo.svg", "notes.md", "fake.png"]) {
      await link(t, name).click();
      await view(t).locator(name === "notes.md" ? ".page h1" : ".text").waitFor();
      if (name !== "notes.md") assert.match(await view(t).locator(".text").innerText(), /hacked=1/);
      assert.equal(await view(t).locator("iframe, script, img, image, [onerror], [onload], [href^=javascript], [style*=fixed]").count(), 0, name);
      if (name === "page.html") await t.shot("html");
      await sleep(150);
      await t.page.keyboard.press("Escape");
    }
    assert.equal(await t.page.evaluate(() => window.hacked), undefined);
    assert.equal(t.page.context().pages().length, 1);
  },
  "a picture is shown, and other files only by name and size": async t => {
    t.write("out/shot.png", png());
    t.write("data.bin", Buffer.from([0, 1, 2, 3]));
    t.write("empty.txt", "");
    t.write("cut.png", png().subarray(0, 40));
    await t.say("Made [the picture](out/shot.png), data.bin, empty.txt and cut.png");
    await link(t, "the picture").click();
    const img = view(t).locator("img");
    await until("the picture is drawn", () => img.evaluate(el => el.complete && el.naturalWidth === 400).catch(() => false));
    await t.shot("picture");
    await t.page.keyboard.press("Escape");
    for (const [name, says] of [["data.bin", "Styr cannot show what is in this kind of file."], ["empty.txt", "This file is empty."], ["cut.png", "This picture could not be shown. The file may be damaged."]]) {
      await link(t, name).click();
      await view(t).getByText(says).waitFor();
      if (name === "data.bin") assert.match(await view(t).locator("header").innerText(), /data\.bin\s+4 bytes/), await t.shot("other");
      await t.page.keyboard.press("Escape");
    }
  },
  "a change and a loss are told while the file is open": async t => {
    t.write("notes.txt", "one\n");
    await t.say("See notes.txt");
    await link(t, "notes.txt").click();
    await view(t).locator(".text", { hasText: "one" }).waitFor();
    await sleep(1100);
    t.write("notes.txt", "two\n");
    await view(t).getByText("This file has changed since you opened it.").waitFor();
    assert.match(await view(t).locator(".text").innerText(), /one/, "what the user reads stays");
    await t.shot("changed");
    await view(t).getByRole("button", { name: "Show the new version" }).click();
    await view(t).locator(".text", { hasText: "two" }).waitFor();
    await view(t).getByText("after the agent named it").waitFor();
    fs.rmSync(path.join(t.cwd, "notes.txt"));
    await view(t).getByText("This file is no longer there. This is what it held").waitFor();
    await t.page.keyboard.press("Escape");
    await link(t, "notes.txt").click();
    await view(t).getByText("It may have been moved or removed").waitFor();
    await t.shot("gone");
  },
  "a file that may hold secrets is read only after a yes": async t => {
    t.write(".env", "KEY=hidden\n");
    await t.say("Put the key in .env");
    await link(t, ".env").click();
    await view(t).getByText("Files like this often hold passwords or keys.").waitFor();
    assert.ok(!t.heard().includes("hidden"), "the window has not got it");
    await t.shot("secret");
    await view(t).getByRole("button", { name: "Show contents" }).click();
    await view(t).locator(".text", { hasText: "KEY=hidden" }).waitFor();
  },
  "a file made after it was named becomes a link when the agent is done": async t => {
    await t.say("I will write later.md");
    await sleep(300);
    assert.equal(await link(t, "later.md").count(), 0);
    t.write("later.md", "now\n");
    await t.say("Something else");
    await link(t, "later.md").first().waitFor();
  },
  "nothing is asked while the text is being written": async t => {
    t.write("a.md", "a\n");
    await t.box.fill(`See a.md. ${"word ".repeat(200)}`);
    await t.box.press("Enter");
    await t.page.locator(".reply.writing").waitFor();
    while (await t.page.locator(".reply.writing").count()) assert.equal(t.asked().length, 0);
    await link(t, "a.md").waitFor();
    assert.equal(t.asked().length, 1);
  },
  "an older server gives plain names and no errors": async t => {
    await t.page.route(/\/(named|file)(\?|$)/, route => route.fulfill({ status: 404, headers: { "access-control-allow-origin": windowOrigin } }));
    t.write("a.md", "a\n");
    await t.say("See a.md");
    await t.say("And a.md again");
    await sleep(300);
    assert.equal(await t.page.locator(".named, .toast").count(), 0);
  },
  "Esc held or pressed twice closes the file and does not stop the agent": async t => {
    t.write("a.md", "a\n");
    await t.say("See a.md");
    await t.box.fill("lov");
    await t.box.press("Enter");
    await t.page.locator(".ask").waitFor();
    await link(t, "a.md").first().click();
    await view(t).locator(".page").waitFor();
    const before = t.sent().length;
    // Keys that would answer, archive, stop or start something behind it.
    for (const key of ["1", "Control+e", "Control+n", "x"]) await t.page.keyboard.press(key);
    for (let i = 0; i < 4; i++) await t.page.keyboard.down("Escape");
    await t.page.keyboard.up("Escape");
    await t.page.keyboard.press("Escape");
    await view(t).waitFor({ state: "hidden" });
    await sleep(300);
    assert.equal(await t.page.locator(".ask").count(), 1, t.sent().slice(before).join("\n"));
    assert.equal(await t.box.inputValue(), "");
    assert.deepEqual(t.sent().slice(before).filter(s => !s.includes("/file?")), []);
  },
  "a narrow window shows the whole file view, and a name in it can be reached": async t => {
    const long = "a/rather/long/way/to/get/to/a/file/with/a/name-that-goes-on-and-on-for-longer-than-the-window.md";
    t.write(long, "# Long\n\n" + "A sentence that needs several lines here. ".repeat(20));
    await t.say(`write file docs/plan.md`);
    await t.say(`See ${long}:2 and ${long}`);
    await t.page.setViewportSize({ width: 380, height: 500 });
    await link(t, "a/rather").nth(1).click();
    await view(t).locator(".page").waitFor();
    const fits = await view(t).evaluate(el => [el, ...el.querySelectorAll("header button")].every(e => {
      const r = e.getBoundingClientRect(); return r.left >= 0 && r.right <= innerWidth && r.top >= 0 && r.bottom <= innerHeight;
    }) && el.querySelector(".body").scrollWidth <= innerWidth);
    assert.ok(fits, "everything is within the window");
    await t.shot("narrow");
    await t.page.keyboard.press("Escape");
    assert.ok(await t.page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await t.shot("narrow-thread");
  },
  "a picture dropped on the file does not go into the message behind it": async t => {
    t.write("a.md", "a\n");
    await t.say("See a.md");
    await link(t, "a.md").click();
    await view(t).locator(".page").waitFor();
    await view(t).locator(".body").evaluate((el, bytes) => {
      const dataTransfer = new DataTransfer();
      dataTransfer.items.add(new File([new Uint8Array(bytes)], "x.png", { type: "image/png" }));
      el.dispatchEvent(new DragEvent("drop", { dataTransfer, bubbles: true, cancelable: true }));
    }, [...png()]);
    await sleep(500);
    assert.equal(await t.page.locator(".composer img").count(), 0);
  },
  "a box in a file does not take the Esc that closes it": async t => {
    t.write("box.md", "# Box\n\n<dialog open>x<dialog open>y\n");
    await t.say("See box.md");
    await link(t, "box.md").click();
    await view(t).locator(".page h1").waitFor();
    await t.page.keyboard.press("Escape");
    await view(t).waitFor({ state: "hidden" });
  },
  "a small file never makes the window stand still": async t => {
    // Marks that are opened and never closed.
    t.write("marks.md", "*a_".repeat(6000));
    // Code that takes long to colour.
    t.write("code.md", "```java\n" + "a".repeat(18000) + "\n```\n");
    t.write("lines.md", "- " + "=\n".repeat(49000));
    t.write("table.md", "|a".repeat(5500) + "|\n" + "|-".repeat(5500) + "|\n" + "b\n".repeat(5500));
    t.write("tags.md", "<b>".repeat(30000));
    // Rows go on after a line with only a tab.
    t.write("tab.md", "|a".repeat(4000) + "|\n" + "|-".repeat(4000) + "|\n\t\n" + "b\n".repeat(4000));
    t.write("cells.md", "|a".repeat(310) + "|\n" + "|-".repeat(310) + "|\n" + "b\n".repeat(310));
    t.write("ruby.md", "<ruby>a<rt>b".repeat(2400));
    t.write("crash.md", "<div>" + "<marquee>x".repeat(300));
    t.write("beside.md", "<div>" + "<marquee>x</marquee>".repeat(1500));
    t.write("word.md", "x".repeat(99000));
    const names = ["word", "marks", "code", "lines", "table", "tags", "tab", "cells", "ruby", "crash", "beside"].map(name => name + ".md");
    await t.say("See " + names.join(" and "));
    await link(t, "marks.md").waitFor();
    await t.page.evaluate(() => {
      window.longest = 0;
      let last = performance.now();
      setInterval(() => { const now = performance.now(); window.longest = Math.max(window.longest, now - last); last = now; }, 20);
    });
    for (const name of names) {
      await t.page.evaluate(() => { window.longest = 0; });
      await link(t, name).click();
      await view(t).locator(".page, .text").first().waitFor({ timeout: 40000 });
      await sleep(100);
      const longest = await t.page.evaluate(() => window.longest);
      assert.ok(longest < 1000, `${name} held up the window for ${Math.round(longest)} ms`);
      await t.page.keyboard.press("Escape");
      await view(t).waitFor({ state: "hidden" });
      await sleep(500);
    }
  },
  "a file that cannot be drawn as a page is still shown": async t => {
    t.write("deep.md", ">".repeat(5000) + " the end\n");
    await t.say("See deep.md");
    await link(t, "deep.md").click();
    await view(t).locator(".page, .text").first().waitFor();
  },
  "messages about a thread do not make a missing name be asked about again": async t => {
    await t.say("See missing.md");
    await until("the first question", () => t.asked().length);
    await sleep(1000);
    const before = t.asked().length;
    await t.box.fill("word ".repeat(400));
    await t.box.press("Enter");
    await t.page.locator(".reply.writing").waitFor();
    // Counted before looking, since the agent may finish in between.
    for (let asked = t.asked().length; await t.page.locator(".reply.writing").count(); asked = t.asked().length) assert.equal(asked, before);
  },
  "a slow answer about the open file is waited for, not asked for again": async t => {
    t.write("a.md", "a\n");
    await t.say("See a.md");
    let asked = 0;
    await t.page.route(/facts=true/, () => { asked++; });
    await link(t, "a.md").click();
    await view(t).locator(".page").waitFor();
    await sleep(7000);
    assert.equal(asked, 1);
  },
};

async function run(browser, name) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "styr-open-files-"));
  const cwd = path.join(home, "project");
  fs.mkdirSync(cwd);
  const child = spawn(path.join(debug, "styrd"), [], { stdio: "ignore", env: { ...process.env, HOME: home, STYR_HOME: home, STYR_PORT: "0",
    STYR_DEV_ORIGIN: windowOrigin, STYR_CLAUDE: path.join(debug, "fake_claude"), FAKE_PACE: "1" } });
  const exited = new Promise(resolve => { child.once("exit", resolve); child.once("error", resolve); });
  let context, api, failed;
  try {
    await until("styrd starts", () => fs.existsSync(path.join(home, "port")) && fs.readFileSync(path.join(home, "port"), "utf8"));
    const [port, token] = ["port", "token"].map(file => fs.readFileSync(path.join(home, file), "utf8").trim());
    api = (url, data) => fetch(`http://127.0.0.1:${port}/api/${url}`, { method: "POST",
      headers: { authorization: "Bearer " + token, "content-type": "application/json" }, body: JSON.stringify(data) });
    assert.equal((await api("trust", { cwd })).status, 200);
    context = await browser.newContext({ viewport: { width: 1200, height: 800 }, deviceScaleFactor: process.env.STYR_SHOTS ? 2 : 1,
      colorScheme: process.env.STYR_SCHEME || "dark" });
    const page = await context.newPage();
    page.setDefaultTimeout(8000);
    const sent = [], asked = [], heard = [], errors = [];
    page.on("request", r => { if (r.method() !== "OPTIONS") { sent.push(r.method() + " " + r.url()); if (r.url().endsWith("/named")) asked.push(r.postData()); } });
    page.on("response", r => { if (r.url().includes("/file?")) r.text().then(text => heard.push(text), () => {}); });
    page.on("pageerror", e => errors.push(e.message));
    await page.addInitScript(folder => { localStorage.folder = folder; }, cwd);
    await page.goto(`${windowOrigin}/#port=${port}&token=${token}`);
    const box = page.locator("main .composer textarea");
    await page.getByRole("button", { name: "Choose folder" }).waitFor();
    await sleep(300);
    let turns = 0;
    await cases[name]({
      page, box, cwd, sent: () => sent, asked: () => asked, heard: () => heard.join(),
      write(file, bytes) {
        fs.mkdirSync(path.dirname(path.join(cwd, file)), { recursive: true });
        fs.writeFileSync(path.join(cwd, file), bytes);
      },
      async say(text) {
        await box.fill(text);
        await box.press("Enter");
        await page.locator("main .row.turn").nth(turns++).waitFor();
      },
      async shot(what) {
        if (!process.env.STYR_SHOTS) return;
        await page.mouse.move(0, 0);
        await page.screenshot({ path: path.join(process.env.STYR_SHOTS, `${what}-${process.env.STYR_SCHEME || "dark"}.png`) });
      },
    });
    assert.deepEqual(errors, []);
  } catch (e) { failed = `${name}: ${e.message.split("\n").slice(0, 12).join(" | ")}`; }
  finally {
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
  // The rules the installed window has, so that a picture they would stop does not pass here.
  const { csp } = JSON.parse(fs.readFileSync("shell/tauri.conf.json", "utf8")).app.security;
  const windowServer = require("node:http").createServer((req, res) => {
    const name = new URL(req.url, "http://127.0.0.1").pathname;
    const file = path.join(dist, name === "/" ? "index.html" : name);
    if (!file.startsWith(dist + path.sep) || !fs.existsSync(file)) return res.writeHead(404).end();
    res.writeHead(200, { "Content-Type": types[path.extname(file)] || "application/octet-stream", "Content-Security-Policy": csp });
    res.end(fs.readFileSync(file));
  });
  let browser;
  try {
    await new Promise(resolve => windowServer.listen(0, "127.0.0.1", resolve));
    windowOrigin = "http://127.0.0.1:" + windowServer.address().port;
    const own = process.env.STYR_TEST_CHROME;
    browser = await chromium.launch(own ? { executablePath: own } : { channel: "chrome" });
    console.log("Chrome", browser.version());
    const wanted = process.argv.slice(2);
    for (const name of wanted) assert.ok(cases[name], "Unknown case: " + name);
    const left = wanted.length ? wanted : Object.keys(cases), failed = [];
    await Promise.all(Array.from({ length: 3 }, async () => {
      while (left.length) failed.push(await run(browser, left.shift()));
    }));
    assert.equal(failed.filter(Boolean).length, 0, "\n" + failed.filter(Boolean).join("\n"));
  } finally {
    await browser?.close();
    windowServer.closeAllConnections();
    await new Promise(resolve => windowServer.close(resolve));
  }
})().catch(e => { console.error(e.message); process.exitCode = 1; });
