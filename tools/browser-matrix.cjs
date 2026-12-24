// Builds this checkout and runs every browser test in every browser it supports, some at a time.
//
//   node tools/browser-matrix.cjs                       everything
//   node tools/browser-matrix.cjs window decision-race  only these tests
//
// One line for each test and browser, and the whole output of those that fail. The exit code is 1 if anything failed or
// could not run, also for want of a browser. A test must exit with 0 and also report that it reached its end.
// ENGINE picks one browser. JOBS says how many run at once and MATRIX_SECONDS how long one may take.
// Needs Node 22.13, Python 3, `npm ci --prefix app`, Rust, and Playwright with Firefox, WebKit and Chrome on NODE_PATH.
const { spawn } = require("node:child_process");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { setTimeout: sleep } = require("node:timers/promises");

const root = path.resolve(__dirname, "..");
const browsers = ["firefox", "chrome", "webkit"];

// Slowest first, so that none of them is left to run alone at the end.
const tests = [
  ["tests/duplicate-picture.cjs", { only: "chrome", preview: true }],
  ["tests/withdraw-recovery.test.cjs --tab-pictures"],
  ["tests/withdraw-recovery.test.cjs"],
  ["tests/withdraw-recovery.test.cjs --close"],
  ["tests/withdraw-recovery.test.cjs --first"],
  ["tests/withdraw-recovery.test.cjs --revision"],
  ["tests/interrupt-focus.test.cjs"],
  ["tests/reading-jump.test.cjs"],
  ["tests/decision-race.test.cjs"],
  ["tests/walkthrough.test.cjs"],
  ["tests/withdraw-recovery.test.cjs --large"],
  ["tests/withdraw-recovery.test.cjs --narrow"],
  ["tests/reading-jump.test.cjs --return"],
  ["tests/deny-reflow.test.cjs"],
  ["tests/reading-jump.test.cjs --switch"],
  ["tests/withdraw-recovery.test.cjs --decisions"],
  ["tests/withdraw-recovery.test.cjs --drafts"],
  ["tests/withdraw-recovery.test.cjs --replacement"],
  ["tools/preview/decisions.test.cjs", { preview: true }],
  ["tests/queued-group.test.cjs"],
  ["tests/outbox-withdrawn.test.cjs"],
  ["tests/approval-style.test.cjs"],
  ["tests/withdraw-recovery.test.cjs --outbox"],
  ["tools/preview/reset.test.cjs", { preview: true }],
  ["tests/take-back.test.cjs"],
  ["tests/window.test.cjs"],
  ["tests/reading-jump.test.cjs --leave"],
  ["tests/reply-redraw.test.cjs"],
  ["tests/read-thread.test.cjs"],
  ["tests/scroll-frames.test.cjs", { only: "chrome" }],
].map(([command, options]) => {
  const [file, ...args] = command.split(" ");
  const name = (file.startsWith("tools/preview/") ? "preview-" : "") + path.basename(file).replace(/([.]test)?[.]cjs$/, "") + args.join("").replace("--", "-");
  return { command, file, args, name, ...options };
});

const leftOut = {
  "tests/withdraw-recovery.test.cjs --withdrawn-id": "passes only against the old server 769e001f",
  "tests/withdraw-recovery.test.cjs --response": "measures time, so it needs the computer to itself",
  "tests/scroll-performance.test.cjs": "measures time in a release build, so it needs the computer to itself",
  "tests/changes.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tests/dictation.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tests/limit.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tests/open-files.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tests/terminal.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tests/undo.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tests/find-in-thread.test.cjs": "times a search in 10,000 messages, so it needs the computer to itself",
  "tests/security-window.test.cjs": "has its own launcher for Chrome alone; run it by hand",
  "tools/preview/verify.cjs": "checks a preview that is being served, from switch.sh",
};

const running = new Set();
let stopped;

/** Runs a command in a process group of its own and gathers its output. Nothing in the group outlives it. */
async function run(command, args, { seconds, ...options }) {
  const began = Date.now();
  const child = spawn(command, args, { stdio: ["ignore", "pipe", "pipe"], ...options, detached: true });
  const output = [];
  for (const stream of [child.stdout, child.stderr]) stream.on("data", data => output.push(data));
  const signal = name => { try { process.kill(-child.pid, name); } catch { /* Already gone. */ } };
  let late = false, force;
  // A browser that hangs can keep a test from ending when asked to.
  const end = () => { signal("SIGTERM"); force ??= setTimeout(signal, 5000, "SIGKILL"); };
  const limit = setTimeout(() => { late = true; end(); }, seconds * 1000);
  running.add(end);
  const code = await new Promise(resolve => {
    child.once("error", error => { output.push(Buffer.from(error.message + "\n")); resolve(null); });
    child.once("exit", (code, name) => resolve(code ?? name));
  });
  clearTimeout(limit);
  clearTimeout(force);
  if (child.pid) signal("SIGKILL");
  // A process that left the group may still hold the output open.
  if (child.pid) await Promise.race([new Promise(resolve => child.once("close", resolve)), sleep(1000)]);
  running.delete(end);
  return { code, late, seconds: (Date.now() - began) / 1000, output: Buffer.concat(output).toString() };
}

/** The window, the preview and the server as this checkout has them, away from app/dist and from builds made meanwhile. */
async function build(scratch) {
  const seconds = 1200;
  const must = async (what, command, args, options) => {
    const { code, output } = await run(command, args, { seconds, cwd: root, ...options });
    if (code !== 0) throw Error(`Could not build ${what}, exit ${code}\n${output}`);
    return output;
  };
  const [plain, preview] = ["window", "preview"].map(name => path.join(scratch, name, "app", "dist"));
  const target = path.resolve(root, process.env.CARGO_TARGET_DIR || "target");
  const results = await Promise.allSettled([
    (async () => {
      await must("the window", "npm", ["run", "build", "--prefix", "app", "--", "--outDir", plain, "--emptyOutDir"]);
      fs.cpSync(plain, preview, { recursive: true });
      await must("the preview", "python3", [path.join(root, "tools/preview/prepare.py"), preview, "00000000"]);
    })(),
    (async () => {
      await must("the server", "cargo", ["build", "--locked", "-p", "styrd", "--bins"], { env: { ...process.env, CARGO_TARGET_DIR: target } });
      fs.mkdirSync(path.join(scratch, "target", "debug"), { recursive: true });
      for (const name of ["styrd", "fake_claude"]) fs.copyFileSync(path.join(target, "debug", name), path.join(scratch, "target", "debug", name));
    })(),
  ]);
  const failed = results.filter(r => r.status === "rejected").map(r => r.reason.message);
  if (failed.length) throw Error(failed.join("\n"));
}

async function matrix(wanted, scratch) {
  const { ENGINE } = process.env;
  const env = { ...process.env, CARGO_TARGET_DIR: path.join(scratch, "target") };
  // Another window, or a run that reports to someone else.
  for (const name of ["APP_DIST", "PROBE_SHA", "PROBE_RUN"]) delete env[name];
  const left = tests.filter(t => !wanted.length || wanted.includes(t.name)).flatMap(test =>
    browsers.filter(b => (!test.only || b === test.only) && (!ENGINE || b === ENGINE)).map(browser => ({ test, browser })));
  if (!left.length) throw Error("No test to run");
  const total = left.length, failed = [], began = Date.now();
  let n = 0;
  await Promise.all(Array.from({ length: jobs() }, async () => {
    while (left.length && !stopped) {
      const { test, browser } = left.shift();
      const tmp = path.join(scratch, String(++n));
      fs.mkdirSync(tmp);
      const { code, late, seconds, output } = await run(process.execPath, [path.join(root, test.file), ...test.args], {
        seconds: limit(), cwd: path.join(scratch, test.preview ? "preview" : "window"), env: { ...env, ENGINE: browser, TMPDIR: tmp } });
      if (stopped) return;
      fs.rmSync(tmp, { recursive: true, force: true, maxRetries: 5 });
      const lines = output.split(/\r?\n/);
      const ended = lines.includes(`PROBE_OK ${test.name} ${browser}`);
      const ok = code === 0 && !late && ended;
      const why = late ? `, stopped after ${limit()} s` : code === 0 && !ended ? ", but it never reached its end" : "";
      console.log(`${ok ? "ok    " : "FAILED"} ${seconds.toFixed(1).padStart(6)} s  exit ${code}  ${test.name} ${browser}${why}`);
      // What a passing test did not try is worth knowing. Of a failing one, everything is.
      for (const line of ok ? lines.filter(line => line.startsWith("SKIPPED")) : lines) console.log("    " + line);
      if (!ok) failed.push(`${test.name} ${browser}`);
    }
  }));
  if (stopped) return;
  console.log(`${total - failed.length} of ${total} passed in ${Math.round((Date.now() - began) / 1000)} s, ${jobs()} at a time`);
  if (failed.length) console.log("Failed: " + failed.join(", "));
  return !failed.length;
}

const whole = (name, otherwise) => {
  const value = process.env[name] ?? otherwise;
  if (/^[1-9][0-9]{0,4}$/.test(value)) return Number(value);
  throw Error(name + " must be a positive whole number");
};
const jobs = () => whole("JOBS", Math.max(2, os.availableParallelism()));
const limit = () => whole("MATRIX_SECONDS", 300);

async function main(wanted) {
  try {
    jobs(), limit();
    for (const name of wanted) if (!tests.some(t => t.name === name)) throw Error(`Unknown test: ${name}\nOne or more of: ${tests.map(t => t.name).join(", ")}`);
    if (![undefined, ...browsers].includes(process.env.ENGINE)) throw Error(`ENGINE must be ${browsers.join(", ")}, or unset`);
  } catch (error) {
    console.error(error.message);
    return 2;
  }
  for (const [name, number] of Object.entries({ SIGINT: 130, SIGTERM: 143, SIGHUP: 129 })) {
    process.on(name, () => { stopped ??= number; for (const end of running) end(); });
  }
  // Kept short. Chrome puts a socket in here and does not start when its path passes about 100 characters.
  const scratch = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "styr")));
  try {
    await build(scratch);
    const passed = !stopped && await matrix(wanted, scratch);
    return stopped ?? (passed ? 0 : 1);
  } catch (error) {
    if (!stopped) console.error(error.message);
    return stopped ?? 1;
  } finally { fs.rmSync(scratch, { recursive: true, force: true, maxRetries: 5 }); }
}

module.exports = { tests, leftOut };
if (require.main === module) main(process.argv.slice(2)).then(code => { process.exitCode = code; });
