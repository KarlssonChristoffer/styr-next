// Run via node tests/withdraw-recovery.test.cjs --narrow with a built window and debug binaries.
const assert = require("node:assert/strict");

module.exports = async function narrow(page, api, id, cwd) {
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
  const size = (width, height) => page.setViewportSize({ width, height });
  const settle = () => page.waitForTimeout(450); // The window ignores answers this long after a switch or a new card.

  await rows.first().click();
  await actions.nth(2).waitFor();
  await page.evaluate(() => document.fonts.ready);
  await page.keyboard.press("Control+j");
  await page.locator("nav .toast").waitFor(); // No other thread waits yet.

  // The minimum desktop window, also at effective 150% and 200% zoom, and both sides of the limit.
  const failures = [];
  for (const [width, height] of [[760,480],[552,349],[551,349],[507,320],[380,240],[320,300],[390,420],[1280,840]]) {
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

  // A notice is seen from the chat, clear of the answers.
  await page.keyboard.press("Escape");
  await page.keyboard.press("Control+j");
  const toast = page.locator(".toast");
  assert.ok(await toast.evaluate(reachable, false), "Read the notice in the chat");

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

  await threads.tap();
  await page.locator(`nav .thread:not(.here)`).first().tap();
  await actions.nth(2).waitFor();
  assert.equal(await page.evaluate(() => localStorage.open), id);
  await settle();
  assert.deepEqual(settled, []);
  await actions.last().tap();
  await page.getByText("Då låter jag bli.", { exact: false }).first().waitFor();
  assert.deepEqual(settled, ["deny"]);
  assert.equal((await api("threads/" + id)).items.find(i => i.kind === "ask").status, "denied");
  assert.equal((await api("threads/" + second.id)).items.find(i => i.kind === "ask").status, "open");
};
