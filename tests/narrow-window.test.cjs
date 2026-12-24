// Run via node tests/withdraw-recovery.test.cjs --narrow with a built window and debug binaries.
const assert = require("node:assert/strict");

/** What the test was doing, for a failure in the runner, which hides details that could hold the key to the server. */
let step = "opening the thread";
module.exports = async function narrow(...args) {
  try { await run(...args); } catch (error) {
    console.error("Failed while " + step + (error instanceof assert.AssertionError ? ": " + error.message.split("\n")[0] : ""),
      error.stack.split("\n").flatMap(s => s.match(/narrow-window\.test\.cjs:\d+/) ?? []).join(" "));
    throw error;
  }
};

async function run(page, api, id, cwd) {
  const panel = page.locator(".decision");
  const actions = page.locator(".ask footer button");
  const rows = page.locator("nav .thread");
  const row = page.locator("nav .thread.here");
  const box = page.locator("main textarea");
  const search = page.locator("nav input");
  const bar = page.locator(".app > .switch");
  const threads = bar.getByRole("button", { name: "Threads", exact: true });
  const chat = bar.getByRole("button", { name: "Chat", exact: true });
  /** Everything that would settle a permission: an answer, a stop or an archived thread. */
  const settled = [];
  page.on("request", r => {
    const action = r.url().split("/").at(-1);
    if (r.method() === "POST" && ["answer", "stop"].includes(action)) settled.push(r.postDataJSON()?.choice ?? action);
    if (r.method() === "PATCH" && r.postDataJSON().archived) settled.push("archive");
  });
  const focused = locator => locator.evaluate(el => el === document.activeElement);
  const reachable = (el, scroll) => {
    if (scroll) el.scrollIntoView({ block: "nearest", inline: "nearest" });
    const r = el.getBoundingClientRect();
    return r.left >= 0 && r.right <= innerWidth && [r.top + 2, r.bottom - 2].every(y =>
      el.contains(document.elementFromPoint(r.left + r.width / 2, y)));
  };
  // A resize reaches the page first. The panes follow with the next frame.
  const size = async (width, height) => {
    await page.setViewportSize({ width, height });
    await page.waitForFunction(([width, height]) => innerWidth === width && innerHeight === height &&
      matchMedia("(width < 552px)").matches === width < 552 && (document.querySelector(".app > .switch").offsetWidth > 0) === width < 552, [width, height]);
    await page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(done)))));
  };
  const settle = () => page.waitForTimeout(450); // The window ignores answers this long after a switch or a new card.

  await rows.first().click();
  await actions.nth(2).waitFor();
  await page.evaluate(() => document.fonts.ready);
  await page.keyboard.press("Control+j");
  await page.locator("nav .toast").waitFor(); // No other thread waits yet.

  // The minimum desktop window, also at effective 150% and 200% zoom, and both sides of the limit.
  const failures = [];
  for (const [width, height] of [[760,480],[552,349],[551,349],[507,320],[380,240],[320,300],[390,420],[1280,840]]) {
    step = `reaching everything at ${width}x${height}`;
    await size(width, height);
    for (const selector of [".why", "pre", ".covers"]) {
      if (!await panel.locator(selector).evaluate(reachable, true)) failures.push([width, selector]);
    }
    for (let i = 0; i < 3; i++) {
      if (!await actions.nth(i).evaluate(reachable, true)) failures.push([width, i]);
    }
    assert.equal(await rows.first().isVisible(), width >= 552, "Only a narrow window hides the list at " + width);
    assert.equal(await bar.isVisible(), width < 552, "Only a narrow window needs a switch at " + width);
    if (width < 552) {
      await box.focus();
      for (let i = 0; i < 3; i++) {
        await page.keyboard.press(String(i + 1));
        if (!await actions.nth(i).evaluate(reachable, false)) failures.push([width, "key", i]);
      }
      await page.keyboard.press("Escape");
      // Opening the thread shows every answer at once, without looking for them.
      await page.reload();
      await actions.nth(2).waitFor();
      await page.evaluate(() => document.fonts.ready);
      for (let i = 0; i < 3; i++) {
        if (!await actions.nth(i).evaluate(reachable, false)) failures.push([width, "opened", i]);
      }
      // A mouse wheel gets to the message box and back to the thread's name.
      for (const [selector, by] of [["main textarea", 900], ["main h1", -900]]) {
        await page.locator(".ask footer").hover({ position: { x: 2, y: 2 } }).catch(() => page.locator(".foot").hover());
        await page.mouse.wheel(0, by);
        await page.waitForTimeout(200);
        if (!await page.locator(selector).evaluate(reachable, false)) failures.push([width, "wheel", selector]);
      }
    }
  }
  console.log("Clipped controls", failures);
  assert.deepEqual(failures, []);

  step = "revealing a hidden choice";
  // A choice the chat scrolled out of sight is shown before Enter may take it.
  await size(380, 240);
  await settle();
  await box.focus();
  await page.keyboard.press("3");
  await page.locator("main").evaluate(el => el.scrollTop = 0);
  assert.equal(await actions.nth(2).evaluate(reachable, false), false);
  await page.keyboard.press("Enter");
  assert.ok(await actions.nth(2).evaluate(reachable, false), "Show the choice first");
  assert.deepEqual(settled, []);

  step = "reading a notice in the chat";
  // A notice is seen from the chat, clear of the answers.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+j");
  const toast = page.locator(".toast");
  assert.ok(await toast.evaluate(reachable, false), "Read the notice in the chat");

  step = "using keys in the list";
  // Another thread waits as well.
  const second = await api("threads", { cwd, text: "lov två", images: [], uuid: crypto.randomUUID() });
  await bar.getByText("1 other waiting", { exact: true }).waitFor();

  // The choice above is forgotten once the list has covered it.
  await page.keyboard.press("3");
  await threads.tap();
  assert.ok(await row.isVisible() && !await box.isVisible());
  assert.ok(await focused(row), "The list starts at the open thread");
  await bar.getByText("2 waiting", { exact: true }).waitFor();
  assert.equal(await rows.filter({ has: page.locator(".signal.you") }).count(), 2);
  // Neither key may touch the thread behind the list.
  await page.keyboard.press("Control+e");
  await page.keyboard.press("Control+e");
  await page.keyboard.press("Escape");
  assert.ok(await focused(box), "Escape goes back to the message box");
  await page.keyboard.press("Escape");
  await page.keyboard.press("Enter");
  await settle();
  await page.keyboard.press("Enter");
  assert.equal(await actions.filter({ has: page.locator(".marked") }).count() + await panel.locator(".marked").count(), 0);
  assert.deepEqual(settled, []);

  // A digit in the list is a search, not a choice in the chat behind it.
  await threads.click();
  await page.keyboard.press("1");
  assert.equal(await search.inputValue(), "1");
  assert.equal(await page.locator(".ask .marked").count(), 0);
  await page.keyboard.press("Escape");
  await settle();
  await page.keyboard.press("Enter");
  // One Ctrl+E in the chat only asks. A second in the list does nothing.
  await page.keyboard.press("Control+e");
  await page.locator("main > header").getByRole("button", { name: /Archive anyway/ }).waitFor();
  await threads.click();
  await page.keyboard.press("Control+e");
  await page.keyboard.press("Escape");
  await settle();
  assert.deepEqual(settled, []);

  step = "holding Enter on a thread";
  // A held or repeated Enter on a thread stops at the chat.
  await threads.focus();
  await page.keyboard.press("Enter");
  assert.ok(await focused(row));
  await page.keyboard.down("Enter");
  assert.ok(await focused(box));
  await box.fill("not sent");
  await settle();
  for (let i = 0; i < 3; i++) await page.keyboard.down("Enter");
  await page.keyboard.up("Enter");
  assert.equal(await box.inputValue(), "not sent");
  await box.fill("");
  assert.deepEqual(settled, []);

  step = "double clicking a thread";
  // The second click of a double click lands where an answer or Stop may be. Try each of them.
  for (const target of [actions.first(), actions.nth(2), page.locator(".stop")]) {
    await target.evaluate(el => el.scrollIntoView({ block: "nearest" }));
    const place = await target.boundingBox();
    const [x, y] = [place.x + place.width / 2, place.y + Math.min(place.height, 8)];
    await threads.click();
    await settle();
    await row.evaluate(el => el.click());
    await page.mouse.click(x, y);
    assert.ok(await panel.isVisible());
  }
  await page.waitForTimeout(100);
  assert.deepEqual(settled, []);

  step = "double clicking slowly";
  // A slow double click is still one gesture that began on the list. Windows allows 500 ms between the presses by default.
  await size(380, 420);
  const pane = page.locator("nav .scroll");
  for (const [pause, held] of [[250, 200], [420, 40]]) {
    await actions.first().evaluate(el => el.scrollIntoView({ block: "nearest" }));
    const place = await actions.first().boundingBox();
    await threads.click();
    await settle();
    // Put the row where Allow will be, so both clicks land in the same place.
    const from = await row.boundingBox();
    const down = place.y + place.height / 2 - from.y - from.height / 2;
    assert.ok(down > 0);
    await pane.evaluate((el, by) => { el.style.paddingTop = by + "px"; }, down);
    await page.mouse.move(place.x + place.width / 2, place.y + place.height / 2);
    await page.mouse.down({ clickCount: 1 });
    await page.mouse.up({ clickCount: 1 });
    assert.ok(await box.isVisible(), "The first click opens the chat");
    await page.waitForTimeout(pause);
    await page.mouse.down({ clickCount: 2 });
    await page.waitForTimeout(held);
    await page.mouse.up({ clickCount: 2 });
    await page.waitForTimeout(200);
    assert.deepEqual(settled, [], `Second press after ${pause} ms, held for ${held} ms`);
    await pane.evaluate(el => { el.style.paddingTop = ""; });
  }
  await size(380, 240);

  // Touch and pen do not count their presses everywhere, and a mouse may be set to wait 900 ms.
  const again = async (pause, tap) => {
    step = `pressing twice ${pause} ms apart by ${tap ? "touch" : "mouse"}`;
    await size(380, 420);
    await actions.first().evaluate(el => el.scrollIntoView({ block: "nearest" }));
    const place = await actions.first().boundingBox();
    const [x, y] = [place.x + place.width / 2, place.y + place.height / 2];
    await threads.click();
    await settle();
    const from = await row.boundingBox();
    await pane.evaluate((el, by) => { el.style.paddingTop = by + "px"; }, y - from.y - from.height / 2);
    const press = () => tap ? page.touchscreen.tap(x, y) : page.mouse.click(x, y);
    await press();
    assert.ok(await box.isVisible(), "The first press opens the chat");
    await page.waitForTimeout(pause);
    await press();
    await page.waitForTimeout(200);
    assert.deepEqual(settled, []);
    assert.ok(await focused(box), "The second press does not move the focus to an answer");
    await pane.evaluate(el => { el.style.paddingTop = ""; });
  };
  await again(600, true);
  await again(850, false);
  await size(380, 240);

  // Puts the open thread's row where a part of the chat will be, so that every press lands in the same place.
  const rowOver = async target => {
    await size(380, 420);
    await settle();
    await target.evaluate(el => el.scrollIntoView({ block: "nearest" }));
    const place = await target.boundingBox();
    const [x, y] = [place.x + place.width / 2, place.y + place.height / 2];
    await threads.click();
    await settle();
    const from = await row.boundingBox();
    const down = y - from.y - from.height / 2;
    assert.ok(down > 0);
    await pane.evaluate((el, by) => { el.style.paddingTop = by + "px"; }, down);
    await page.mouse.move(x, y);
  };
  const press = async (held, clickCount) => {
    await page.mouse.down({ clickCount });
    await page.waitForTimeout(held);
    await page.mouse.up({ clickCount });
  };
  step = "pressing again after a long press";
  // The chat appears when the first press ends, so that is where the second begins.
  await rowOver(actions.first());
  await press(700, 1);
  assert.ok(await box.isVisible(), "The first press opens the chat");
  await page.waitForTimeout(420);
  await press(40, 1);
  await page.waitForTimeout(200);
  assert.deepEqual(settled, []);
  await pane.evaluate(el => { el.style.paddingTop = ""; });

  step = "pressing again and again";
  // Ignored presses do not make the wait longer, also when the system counts them all together.
  for (const counted of [false, true]) {
    await rowOver(actions.first());
    // Counted right behind the window's own guard, and kept from the answer.
    await page.evaluate(() => {
      window.reached = [];
      window.count = e => {
        if (!e.target.closest("main")) return;
        window.reached.push(e.timeStamp);
        e.stopPropagation();
      };
      document.addEventListener("click", window.count, true);
    });
    await press(0, 1);
    const start = await page.evaluate(() => performance.now());
    for (let i = 2; i < 6; i++) {
      await page.waitForTimeout(450);
      await press(0, counted ? i : 1);
    }
    const reached = await page.evaluate(() => (document.removeEventListener("click", window.count, true), window.reached));
    assert.ok(reached.length >= 2, `Only the first second is ignored, counted: ${counted}, reached: ${reached.length}`);
    assert.ok(reached[0] - start > 850, "The first second is ignored");
    assert.deepEqual(settled, []);
    await pane.evaluate(el => { el.style.paddingTop = ""; });
  }
  await size(380, 240);
  await settle();

  step = "pasting in the list";
  // Pasted and dropped text follows the letters to the search, also when the hidden message box had the caret last.
  const hidden = () => box.evaluate(el => el.value);
  await threads.click();
  await page.keyboard.type("klistrat");
  await page.keyboard.press("Control+a");
  await page.keyboard.press("Control+x");
  await page.keyboard.press("Escape");
  await box.fill("mitt utkast");
  await threads.click();
  assert.ok(await focused(row));
  await page.keyboard.press("Control+v");
  assert.equal(await hidden(), "mitt utkast", "Nothing reaches the hidden message box");
  assert.equal(await search.inputValue(), "klistrat");
  assert.ok(await focused(search));
  await page.keyboard.press("End");
  await page.keyboard.press("Control+v");
  assert.equal(await search.inputValue(), "klistratklistrat", "The search field pastes as usual");
  await page.keyboard.press("Escape");
  // Dictation puts whole words where the caret is, without any key.
  await threads.click();
  await page.keyboard.insertText("dikterat");
  assert.equal(await hidden(), "mitt utkast", "Dictation does not reach the hidden message box");
  const give = (selector, type, text, file) => page.locator(selector).first().evaluate((el, [type, text, file]) => {
    const data = new DataTransfer();
    if (text) data.setData("text/plain", text);
    if (file) data.items.add(new File(["picture"], "a.png", { type: "image/png" }));
    const init = { bubbles: true, cancelable: true };
    const event = type === "paste" ? new ClipboardEvent(type, { ...init, clipboardData: data }) : new DragEvent(type, { ...init, dataTransfer: data });
    if (type === "paste") Object.defineProperty(event, "clipboardData", { value: data });
    el.dispatchEvent(event);
    return event.defaultPrevented;
  }, [type, text, file]);
  for (const [selector, type] of [["nav .thread.here", "drop"], ["nav input", "drop"], ["main textarea", "paste"]]) {
    step = `text by ${type} on ${selector}`;
    if (type === "drop") assert.ok(await give(selector, "dragover", "två\nrader"));
    assert.ok(await give(selector, type, "två\nrader"));
    assert.equal(await search.inputValue(), "två rader");
    assert.equal(await hidden(), "mitt utkast");
    await search.fill(""); // Shows the threads again.
  }
  for (const [selector, type] of [["nav .thread.here", "paste"], ["nav input", "paste"], ["nav .thread.here", "drop"], ["main textarea", "paste"]]) {
    step = `a picture by ${type} on ${selector}`;
    if (type === "drop") await give(selector, "dragover", "", true);
    assert.ok(await give(selector, type, "", true), "The window does not open the file");
    await page.locator("nav .toast", { hasText: "Open the chat to attach an image." }).waitFor();
    await page.waitForTimeout(100);
    assert.equal(await page.locator("main .images img").count(), 0, "No picture in the hidden message box");
    assert.equal(await page.locator(".composer.over").count(), 0);
  }
  step = "returning to the chat after a paste";
  await search.focus();
  await page.keyboard.press("Escape");
  assert.equal(await hidden(), "mitt utkast");
  await box.fill("");
  await settle();
  await page.keyboard.press("Enter");
  // In the chat both still go to the message box.
  await give("main", "paste", "i chatten");
  assert.equal(await hidden(), "i chatten");
  await box.fill("");
  await page.waitForTimeout(100);
  assert.deepEqual(settled, []);

  step = "using the shortcuts";
  // Letters typed in the list search it. The other shortcuts lead to the chat, with the keyboard in the message box.
  await threads.click();
  await page.keyboard.type("lov");
  assert.equal(await search.inputValue(), "lov");
  await page.keyboard.press("Escape");
  assert.ok(await focused(box));
  for (const [key, opened] of [["n", null], ["j", "any"], ["ArrowDown", "any"], ["ArrowUp", "any"]]) {
    await page.keyboard.press("Control+k");
    assert.ok(await focused(search) && !await box.isVisible(), "Ctrl+K opens the search");
    await page.keyboard.press("Escape");
    await threads.click();
    await page.keyboard.press("Control+" + key);
    assert.ok(await box.isVisible() && await focused(box), "Ctrl+" + key + " opens the chat");
    assert.equal(!!await page.evaluate(() => localStorage.open), opened !== null);
  }
  await page.keyboard.press("Control+k");
  await search.fill("lov två");
  await page.keyboard.press("Enter");
  assert.equal(await page.evaluate(() => localStorage.open), second.id);
  await actions.nth(2).waitFor();
  assert.ok(await focused(box));

  step = "changing the size with the list open";
  // Reading place and search survive a change of size. A wide window shows both.
  await page.keyboard.press("Control+k");
  await size(760, 480);
  assert.ok(await box.isVisible() && await search.isVisible() && await focused(search));
  await size(380, 240);
  assert.ok(await search.isVisible() && await focused(search) && !await box.isVisible(), "Keep the pane with the keyboard");
  await size(760, 480);
  await box.focus();
  await size(380, 240);
  assert.ok(await box.isVisible() && await focused(box));
  await page.locator("main").evaluate(el => el.scrollTop = 40);
  await threads.click();
  await chat.click();
  assert.equal(await page.locator("main").evaluate(el => el.scrollTop), 40);

  step = "denying one request by touch";
  await threads.tap();
  await page.locator(`nav .thread:not(.here)`).first().tap();
  await actions.nth(2).waitFor();
  assert.equal(await page.evaluate(() => localStorage.open), id);
  await page.waitForTimeout(1100); // A press in the same place sooner than this could belong to the one on the list.
  assert.deepEqual(settled, []);
  await actions.last().tap();
  await page.getByText("Då låter jag bli.", { exact: false }).first().waitFor();
  assert.deepEqual(settled, ["deny"]);
  assert.equal((await api("threads/" + id)).items.find(i => i.kind === "ask").status, "denied");
  assert.equal((await api("threads/" + second.id)).items.find(i => i.kind === "ask").status, "open");
};
