// Run via node tests/withdraw-recovery.test.cjs --narrow with a built window and debug binaries.
const assert = require("node:assert/strict");

module.exports = async function narrow(page, api, id) {
  const panel = page.locator(".decision");
  const actions = page.locator(".ask footer button");
  const row = page.locator("nav .thread").first();
  const answers = [];
  page.on("request", r => {
    if (r.method() === "POST" && r.url().endsWith("/answer")) answers.push(r.postDataJSON().choice);
  });
  await row.click();
  await actions.nth(2).waitFor();
  await page.evaluate(() => document.fonts.ready);
  const reachable = el => {
    el.scrollIntoView({ block: "nearest", inline: "nearest" });
    const r = el.getBoundingClientRect();
    return r.left >= 0 && r.right <= innerWidth && [r.top + 2, r.bottom - 2].every(y =>
      el.contains(document.elementFromPoint(r.left + r.width / 2, y)));
  };
  const failures = [];
  // The minimum desktop window, also at effective 150% and 200% zoom.
  for (const [width, height] of [[760,480],[507,320],[380,240],[320,300],[390,420],[1280,840]]) {
    await page.setViewportSize({ width, height });
    for (const selector of [".why", "pre", ".covers"]) {
      if (!await panel.locator(selector).evaluate(reachable)) failures.push([width, selector]);
    }
    for (let i = 0; i < 3; i++) {
      if (!await actions.nth(i).evaluate(reachable)) failures.push([width, i]);
    }
    if (width >= 760) assert.ok(await row.isVisible());
  }
  console.log("Clipped controls", failures);
  assert.deepEqual(failures, []);
  await page.setViewportSize({ width: 380, height: 240 });
  await page.keyboard.press("Control+k");
  await page.locator("nav input").fill("lov");
  await page.keyboard.press("Enter");
  await panel.waitFor();
  await page.getByRole("button", { name: "Threads", exact: true }).click();
  await row.click();
  await panel.waitFor();
  assert.deepEqual(answers, []);
  await actions.last().click();
  await page.getByText("Då låter jag bli.", { exact: false }).first().waitFor();
  assert.deepEqual(answers, ["deny"]);
  assert.equal((await api("threads/" + id)).items.find(i => i.kind === "ask").status, "denied");
};
