// Runs the real command in a small made-up checkout. No browser, build tool or port is needed.
const assert = require("node:assert/strict");
const { spawn, spawnSync } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const { tests, leftOut } = require("./browser-matrix.cjs");

const root = path.resolve(__dirname, "..");
const pass = `require("./probe-result.cjs")(probe, process.env.ENGINE);`;

/** A checkout where every test passes, apart from the bodies given here by the test's name. */
function checkout(t, bodies = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "styr-matrix-test-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const write = (file, text, mode) => {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text, { mode });
  };
  for (const file of ["tools/browser-matrix.cjs", "tests/probe-result.cjs", "tests/setup.cjs"]) write(file, fs.readFileSync(path.join(root, file)));
  for (const file of new Set(tests.map(t => t.file))) {
    const own = Object.fromEntries(tests.filter(t => t.file === file).map(t => [t.args.join(" "), [t.name, bodies[t.name] ?? pass]]));
    write(file, `const all = ${JSON.stringify(own)}, [probe, body] = all[process.argv.slice(2).join(" ")];
require("node:module").createRequire(${JSON.stringify(dir + "/tests/x.cjs")});
new Function("require", "probe", "process", body)(require("node:module").createRequire(${JSON.stringify(dir + "/tests/x.cjs")}), probe, process);\n`);
  }
  write("bin/npm", `#!/bin/sh\nwhile [ "$1" != --outDir ]; do shift; done\nmkdir -p "$2" && echo built > "$2/index.html"\n`, 0o755);
  write("bin/cargo", `#!/bin/sh\nmkdir -p "$CARGO_TARGET_DIR/debug" && touch "$CARGO_TARGET_DIR/debug/styrd" "$CARGO_TARGET_DIR/debug/fake_claude"\n`, 0o755);
  write("bin/python3", "#!/bin/sh\nexit 0\n", 0o755);
  // Chrome starts. WebKit is not installed.
  write("modules/playwright-core/index.js", `const browser = { close: async () => {} };
exports.chromium = exports.firefox = { launch: async () => browser };
exports.webkit = { launch: async () => { throw Error("Executable doesn't exist at /nowhere/pw_run.sh"); } };\n`);
  fs.mkdirSync(path.join(dir, "tmp"));
  const env = { ...process.env, PATH: dir + "/bin" + path.delimiter + process.env.PATH, NODE_PATH: dir + "/modules", TMPDIR: dir + "/tmp", JOBS: "8" };
  for (const name of ["ENGINE", "CARGO_TARGET_DIR", "MATRIX_SECONDS", "NODE_TEST_CONTEXT"]) delete env[name];
  const command = [path.join(dir, "tools/browser-matrix.cjs")];
  return {
    dir, write, env, command,
    run(args = [], more = {}) {
      const { status, stdout, stderr } = spawnSync(process.execPath, [...command, ...args], { env: { ...env, ...more }, encoding: "utf8", timeout: 60_000 });
      assert.deepEqual(fs.readdirSync(path.join(dir, "tmp")), [], "Nothing is left in the temporary folder");
      return { status, stdout, stderr, lines: stdout.split("\n").filter(line => /^(ok|FAILED) /.test(line)) };
    },
  };
}
const three = ["firefox", "chrome", "webkit"];
const seen = lines => lines.map(line => line.replace(/^(\w+) +[\d.]+ s  exit (\S+)  /, "$1 $2 ")).sort();

test("every test runs once in each of its browsers, with one line and the time", t => {
  const { status, stdout, lines } = checkout(t).run();
  assert.equal(status, 0, stdout);
  assert.deepEqual(seen(lines), tests.flatMap(t => (t.only ? [t.only] : three).map(b => `ok 0 ${t.name} ${b}`)).sort());
  for (const line of lines) assert.match(line, /^ok +\d+[.]\d s  exit 0  \S+ \S+$/);
  assert.match(stdout, new RegExp(`\\n${lines.length} of ${lines.length} passed in \\d+ s, 8 at a time\\n$`));
});

test("a browser that cannot start fails its tests and nobody else's", t => {
  const launch = `const { engines, launch } = require("./setup.cjs");
    (async () => { for (const name of engines()) { await (await launch(name)).close(); require("./probe-result.cjs")(probe, name); } })().catch(() => { process.exitCode = 1; });`;
  const { status, stdout, lines } = checkout(t, { window: launch }).run(["window"]);
  assert.equal(status, 1);
  assert.deepEqual(seen(lines), ["FAILED 1 window webkit", "ok 0 window chrome", "ok 0 window firefox"]);
  assert.match(stdout, /Could not start webkit: Executable doesn't exist at \/nowhere/);
  assert.match(stdout, /\n2 of 3 passed.*\nFailed: window webkit\n$/);
});

test("without Playwright every browser fails", t => {
  const launch = `require("./setup.cjs").launch(process.env.ENGINE).catch(() => { process.exitCode = 1; });`;
  const { status, stdout, lines } = checkout(t, { window: launch }).run(["window"], { NODE_PATH: "" , HOME: "/nowhere" });
  assert.equal(status, 1);
  assert.deepEqual(seen(lines), three.map(b => "FAILED 1 window " + b).sort());
  assert.match(stdout, /Put playwright-core or playwright on NODE_PATH/);
});

test("a test that crashes, is killed, stalls or ends early counts as failed, with its output", t => {
  const here = checkout(t, {
    window: `console.log("before the crash"); setTimeout(() => { throw Error("a crash"); });`,
    "read-thread": `process.kill(process.pid, "SIGKILL");`,
    // Nothing keeps Node alive, so this ends with exit code 0.
    "take-back": `console.log("PROBE_OK take-back webkit"); new Promise(() => {}).then(() => { ${pass} });`,
    "reply-redraw": pass + "process.exitCode = 3;",
    "queued-group": pass + `process.on("SIGTERM", () => {}); setInterval(() => {}, 1000);`,
    "deny-reflow": `console.log("quiet when it passes"); console.log("SKIPPED one case"); ${pass}`,
  });
  const { status, stdout, lines } = here.run(["window", "read-thread", "take-back", "reply-redraw", "queued-group", "deny-reflow"], { ENGINE: "chrome", MATRIX_SECONDS: "2" });
  assert.equal(status, 1);
  assert.deepEqual(seen(lines), ["FAILED 0 take-back chrome, but it never reached its end", "FAILED 1 window chrome", "FAILED 3 reply-redraw chrome",
    "FAILED SIGKILL queued-group chrome, stopped after 2 s", "FAILED SIGKILL read-thread chrome", "ok 0 deny-reflow chrome"]);
  assert.match(stdout, /before the crash[\s\S]*Error: a crash/);
  assert.match(stdout, /\n    SKIPPED one case\n/);
  assert.doesNotMatch(stdout, /quiet when it passes/);
  assert.match(stdout, /\n1 of 6 passed/);
});

test("nothing passes when the build fails", t => {
  for (const [tool, what] of [["npm", "the window"], ["python3", "the preview"], ["cargo", "the server"]]) {
    const here = checkout(t);
    here.write("bin/" + tool, "#!/bin/sh\necho no luck\nexit 7\n", 0o755);
    const { status, stderr, lines } = here.run();
    assert.equal(status, 1);
    assert.deepEqual(lines, []);
    assert.match(stderr, new RegExp(`Could not build ${what}, exit 7\nno luck`));
  }
});

test("a mistake in the request is refused before anything is built", t => {
  const here = checkout(t);
  here.write("bin/npm", "#!/bin/sh\nexit 7\n", 0o755);
  for (const [args, env, says] of [[["windw"], {}, /Unknown test: windw/], [[], { ENGINE: "opera" }, /ENGINE must be/], [[], { ENGINE: "" }, /ENGINE must be/],
    [[], { JOBS: "0" }, /JOBS must be/], [[], { MATRIX_SECONDS: "x" }, /MATRIX_SECONDS must be/]]) {
    const { status, stdout, stderr } = here.run(args, env);
    assert.equal(status, 2);
    assert.equal(stdout, "");
    assert.match(stderr, says);
  }
  // Known, but not in that browser.
  here.write("bin/npm", `#!/bin/sh\nwhile [ "$1" != --outDir ]; do shift; done\nmkdir -p "$2"\n`, 0o755);
  assert.equal(here.run(["scroll-frames"], { ENGINE: "webkit" }).status, 1);
});

test("Ctrl+C ends the tests and what they started, and removes the scratch folder", async t => {
  const here = checkout(t, { window: `const child = require("node:child_process").spawn(process.execPath, ["-e", "setInterval(() => {}, 1000)"], { stdio: "ignore" });
    require("node:fs").writeFileSync(${JSON.stringify(os.tmpdir())} + "/" + process.env.MARK, String(child.pid)); setInterval(() => {}, 1000);` });
  const mark = path.basename(here.dir) + ".pid", file = path.join(os.tmpdir(), mark);
  t.after(() => fs.rmSync(file, { force: true }));
  const child = spawn(process.execPath, [...here.command, "window"], { env: { ...here.env, ENGINE: "chrome", MARK: mark }, stdio: "ignore" });
  for (let i = 0; i < 200 && !(fs.existsSync(file) && fs.readFileSync(file, "utf8")); i++) await new Promise(ok => setTimeout(ok, 50));
  const started = Number(fs.readFileSync(file, "utf8"));
  child.kill("SIGINT");
  assert.deepEqual(await new Promise(resolve => child.once("exit", (...end) => resolve(end))), [130, null]);
  // It would run for ever. Once killed, it stays listed until the system collects it, which can take seconds.
  let listed = true;
  for (let i = 0; i < 200 && listed; i++) {
    try { process.kill(started, 0); await new Promise(ok => setTimeout(ok, 50)); } catch { listed = false; }
  }
  assert(!listed, "What a test started must end with it");
  assert.deepEqual(fs.readdirSync(path.join(here.dir, "tmp")), []);
});

test("every browser test and mode is in the matrix or says why not", () => {
  const files = ["tests", "tools", "tools/preview"].flatMap(dir => fs.readdirSync(path.join(root, dir)).map(name => dir + "/" + name))
    .filter(file => /[.][cm]?js$/.test(file) && !/browser-matrix/.test(file) && /setup[.]cjs|playwright/.test(fs.readFileSync(path.join(root, file), "utf8")));
  const known = new Set([...tests.map(t => t.command), ...Object.keys(leftOut)]);
  const helpers = ["tests/setup.cjs", "tests/delivery.test.mjs", "tests/upgrade-kit.mjs"];
  const parts = [...known].map(command => command.split(" ")[0]);
  assert.deepEqual(files.filter(file => !helpers.includes(file) && !parts.includes(file)), []);
  assert.deepEqual(require("../tests/recovery-options.cjs").modes.map(mode => `tests/withdraw-recovery.test.cjs ${mode}`).filter(command => !known.has(command)), []);
  assert.equal(known.size, tests.length + Object.keys(leftOut).length, "Not both in and out");
  assert.equal(new Set(tests.map(t => t.name)).size, tests.length);
});
