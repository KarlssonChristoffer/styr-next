const test = require("node:test");
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");

test("bad input stops the actual launcher before starting a browser", () => {
  for (const [ENGINE, ...args] of [
    ["invalid"], [""], ["webkit", "--response"], ["chrome", "--tab-pictuers"],
    ["chrome", "--tab-pictures", "--response"], ["firefox", "--close", "--close"],
  ]) {
    const result = spawnSync(process.execPath, [require.resolve("./withdraw-recovery.test.cjs"), ...args],
      { env: { ...process.env, ENGINE }, encoding: "utf8" });
    assert.equal(result.status, 2);
    assert.match(result.stderr, /Usage:/);
    assert.equal(result.stdout, "");
  }
});

test("each probe selects only the requested mode and engines", () => {
  const select = require("./recovery-options.cjs");
  const names = ["chrome", "webkit", "firefox"];
  for (const mode of ["", "--first", "--close", "--decisions", "--revision", "--drafts",
    "--outbox", "--withdrawn-id", "--replacement", "--large", "--tab-pictures", "--response", "--narrow"]) {
    const args = mode ? [mode] : [];
    const engines = mode === "--response" ? ["chrome"] : names;
    assert.deepEqual(select(args, {}), { mode, engines });
    for (const ENGINE of engines) assert.deepEqual(select(args, { ENGINE }), { mode, engines: [ENGINE] });
  }
  for (const ROUNDS of ["0", "", "-1", "x", "1.5"]) {
    assert.equal(select(["--revision"], { ROUNDS }), null);
    assert.equal(select(["--close"], { ROUNDS }), null);
  }
});
