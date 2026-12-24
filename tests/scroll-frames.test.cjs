// No server or project needed. Use the same Playwright and channel as the scrolling measurement.
const assert = require("node:assert/strict");
const test = require("node:test");
const { engines, playwright } = require("./setup.cjs");
const { intervalOf, record, finish, summary } = require("./scroll-performance.test.cjs");

engines(["chrome"]); // The measurement it belongs to is for Chrome only.

test("a handful of plausible intervals and invalid timestamps cannot calibrate a run", () => {
  const ticks = Array.from({ length: 31 }, (_, i) => [i * 16]);
  assert.equal(intervalOf(ticks), 16);
  assert.throws(() => intervalOf(ticks.slice(1)), /calibrat/);
  assert.throws(() => intervalOf([...ticks.slice(1), [NaN], [NaN]]), /calibrat/);
});

test("a scroll that has not arrived must time out, even when frames keep coming", async () => {
  const browser = await playwright().chromium.launch({ channel: process.env.STYR_SCROLL_CHANNEL });
  try {
    const page = await browser.newPage();
    await page.setContent('<main><div class="view" style="overflow:auto;height:100px"><div style="height:1000px"></div></div></main>');
    await page.evaluate(record);
    await assert.rejects(finish(page, 500, 300), /settle/);
    await page.evaluate(record);
    await page.evaluate(() => {
      const view = document.querySelector(".view");
      view.scrollTop = 90;
      requestAnimationFrame(() => {
        const end = performance.now() + 180;
        while (performance.now() < end) { /* deliberate missed frames */ }
        view.scrollTop = 500;
      });
    });
    const frames = await finish(page, 500, 3000);
    assert.deepEqual(frames.slice(-3).map(([, top]) => top), [500, 500, 500]);
    const gaps = frames.slice(1).map(([time], i) => time - frames[i][0]);
    assert(summary([{ gaps, dropped: 0 }], 16).gap_worst_ms > 100);
  } finally { await browser.close(); }
  require("./probe-result.cjs")("scroll-frames", "chrome");
});
