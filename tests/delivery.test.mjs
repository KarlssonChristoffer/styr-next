import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import assert from "node:assert/strict";
import test from "node:test";

const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8").replaceAll("\r\n", "\n");

// Run in workshop by tools/browser-probes.sh.
const probes = ["window", "read-thread", "approval-style", "take-back", "reply-redraw"];

// Not run by the window job. A new script in tests/, or a new test in tools/, belongs in its commands or here with a reason.
const elsewhere = {
  "tests/changes.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/decision-race.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/deny-reflow.test.cjs": "opt-in: browsers",
  "tests/dictation.test.cjs": "opt-in: a browser, a built window and private servers",
  "tests/duplicate-picture.cjs": "opt-in: prepared preview and full Chromium with extension support",
  "tests/find-in-thread.test.cjs": "opt-in: browsers and a private server",
  "tests/interrupt-focus.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/limit.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/narrow-window.test.cjs": "opt-in: withdraw-recovery --narrow",
  "tests/open-files.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/outbox-withdrawn.test.cjs": "opt-in: browsers and a private server",
  "tests/pretend-speech.ts": "helper: the made-up speech in dictation.test.cjs",
  "tests/probe-result.cjs": "helper: browser probes",
  "tests/queued-group.test.cjs": "opt-in: browsers and a built window",
  "tests/reading-jump.test.cjs": "opt-in: browsers and a built window",
  "tests/recovery-options.cjs": "helper: withdraw-recovery",
  "tests/response.cjs": "helper: withdraw-recovery --response",
  "tests/setup.cjs": "helper: browser tests",
  "tests/scroll-frames.test.cjs": "opt-in: controls for scroll-performance, needs a browser",
  "tests/scroll-performance.test.cjs": "opt-in: measurement with a browser and a private server",
  "tests/security-window.test.cjs": "opt-in: a browser and a built window",
  "tests/sqlite-upgrade.test.sh": "opt-in: builds older versions from the full history",
  "tests/upgrade-data.test.mjs": "opt-in: builds three older versions from the full history",
  "tests/upgrade-disk.test.mjs": "opt-in: builds an older version and needs Linux namespaces for a full disk",
  "tests/upgrade-faults.test.mjs": "opt-in: one known fault left, so it fails until that is decided; builds older versions and needs a browser",
  "tests/upgrade-kit.mjs": "helper: the upgrade tests",
  "tests/upgrade-window.test.mjs": "opt-in: builds older versions and windows and needs a browser",
  "tests/undo.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/terminal.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/walkthrough.test.cjs": "opt-in: a browser, a built window and a private server",
  "tests/withdraw-recovery.test.cjs": "opt-in: browsers and a private server",
  "tools/gui/reload.test.mjs": "opt-in: a browser and a private server",
  "tools/preview/decisions.test.cjs": "opt-in: browsers and a prepared preview",
  "tools/preview/reset.test.cjs": "opt-in: browsers and a prepared preview",
  "tools/test-server-windows.test.sh": "server job: Windows only",
};

// Scripts only, hidden ones too. Read the folders, not Git, so this also works in a source archive.
function scriptsIn(folder) {
  return readdirSync(folder, { withFileTypes: true }).flatMap(entry => {
    if (["node_modules", "dist"].includes(entry.name)) return [];
    const file = folder + "/" + entry.name;
    if (entry.isDirectory()) return scriptsIn(file);
    return /[.](?:[cm]?[jt]sx?|sh|py|ps1)$/.test(file) ? [file] : [];
  });
}

// Dots as in x.test.cjs, or Python's own test_x.py and x_test.py.
const isTest = file => /[.](?:test|spec)[.]|(?:^|\/)(?:test_[^/]+|[^/]+_test)[.]py$/.test(file);

// Only an unconditional step with one plain command counts. bash and python3 run their first file, node --test runs all.
function filesRunBy(step) {
  const command = step.match(/^run: (?:node --test((?: +[\w.][\w./-]*)+)|(?:bash|python3) +([\w.][\w./-]*))(?:\s+#.*)?$/);
  return (command?.[1] ?? command?.[2] ?? "").split(" ").filter(Boolean).map(file => path.posix.normalize(file));
}

// Check whole steps so an extra condition or error override cannot hide below a required command.
function requiredJob(name) {
  const jobs = workflow.split(/^jobs:\n/m)[1];
  const job = jobs?.split(/^  (?=[\w-]+:\n)/m).find(block => block.startsWith(name + ":\n"));
  assert.ok(job, "Missing job " + name);
  const [settings, ...steps] = job.split(/^      - /m);
  assert.doesNotMatch(settings, /^    ['"]?(?:if|continue-on-error|defaults)['"]?\s*:/m, name + " must keep the workflow failure rules");
  const clean = steps.map(step => step.trimEnd());
  assert.equal(clean.filter(step => step.includes("actions/checkout@")).length, 1, name + " requires one checkout");
  assert.match(clean[0], /^uses: actions\/checkout@[a-f0-9]{40}(?: #.*)?\n        with: \{ persist-credentials: false \}$/);
  return { settings, steps: clean };
}

test("the window job checks the whole app and delivery workflow", () => {
  const { settings, steps } = requiredJob("window");
  assert.match(settings, /^    runs-on: ubuntu-latest$/m);
  const scripts = JSON.parse(readFileSync("app/package.json", "utf8")).scripts;
  assert.equal(scripts.test, "vitest run");
  assert.equal(scripts.check, "svelte-check --tsconfig ./tsconfig.json --fail-on-warnings");
  assert.equal(scripts.build, "vite build");
  for (const command of [
    "npm ci --prefix app",
    "node --test tests/package.test.mjs tests/delivery.test.mjs",
    "node --test tests/recovery-options.test.cjs",
    "node --test tools/browser-matrix.test.cjs",
    "python3 tools/preview/switch.test.py",
    "bash tools/browser-probes.test.sh",
    "bash tools/test-server.test.sh",
    "npm run check --prefix app",
    "npm test --prefix app",
    "npm run build --prefix app",
    "npm audit --prefix app --include=dev --audit-level=high",
  ]) assert.ok(steps.includes("run: " + command), "Missing or optional command: " + command);
});

test("every script test runs in the window job or says why not", () => {
  const run = requiredJob("window").steps.flatMap(filesRunBy);
  const known = new Set([...run, ...probes.map(name => `tests/${name}.test.cjs`), ...Object.keys(elsewhere)]);
  const files = [...scriptsIn("tests"), ...scriptsIn("tools").filter(isTest)];
  assert.deepEqual(files.filter(file => !known.has(file)), [], "Run these in the window job, or give the reason in elsewhere");
  assert.deepEqual(Object.keys(elsewhere).filter(file => !files.includes(file)), [], "Remove missing files from elsewhere");
});

test("only files a step really runs count, however the path is written", () => {
  for (const [command, ...files] of [
    ["node --test tests/a.test.mjs ./tests/b.test.cjs", "tests/a.test.mjs", "tests/b.test.cjs"],
    ["bash ./tools/a.test.sh # tests/b.test.cjs", "tools/a.test.sh"],
    ["python3 tools/test_a.py", "tools/test_a.py"],
    ["bash tools/unrelated.sh tests/a.test.cjs"],
    ["node --test tests/a.test.mjs || echo tests/b.test.cjs"],
    ["bash tools/a.test.sh\n        if: false"],
  ]) assert.deepEqual(filesRunBy("run: " + command), files, command);
});

test("Python test names count as tests, but runners do not", () => {
  const names = ["tools/a.test.sh", "tools/test_a.py", "tools/preview/a_test.py", "tools/test-server.sh", "tools/probe-timeout.py"];
  assert.deepEqual(names.filter(isTest), names.slice(0, 3));
});

test("hidden scripts are found and documents are not", t => {
  const folder = mkdtempSync(path.join(tmpdir(), "styr-delivery-"));
  t.after(() => rmSync(folder, { recursive: true }));
  mkdirSync(folder + "/.sub");
  for (const name of ["README.md", ".a.test.cjs", ".sub/b.test.sh"]) writeFileSync(folder + "/" + name, "");
  assert.deepEqual(scriptsIn(folder).sort(), [folder + "/.a.test.cjs", folder + "/.sub/b.test.sh"]);
});

const vitest = "app/node_modules/vitest/vitest.mjs";
// CI must never skip this. Elsewhere it needs the installed packages.
test("npm test finds every app test", { skip: !existsSync(vitest) && !process.env.CI && "First run npm ci --prefix app" }, () => {
  // Ask Vitest, since its configuration can come from several files.
  const app = realpathSync("app");
  const listed = execFileSync(process.execPath, [realpathSync(vitest), "list", "--filesOnly", "--json"], { cwd: app, encoding: "utf8" });
  const found = new Set(JSON.parse(listed).map(({ file }) => "app/" + path.relative(app, file).replaceAll("\\", "/")));
  const files = scriptsIn("app").filter(file => /[.](?:test|spec)(?:[.]svelte)?[.][cm]?[jt]sx?$/.test(file));
  assert.ok(files.length, "No app tests");
  assert.deepEqual(files.filter(file => !found.has(file)), [], "npm test does not run these");
});

test("both server platforms require Clippy and the full locked suite, with formatting on Linux", () => {
  const { settings, steps } = requiredJob("server");
  assert.match(settings, /^    runs-on: \$\{\{ matrix\.os \}\}$/m);
  assert.ok(steps.includes("run: cargo fmt --check -p styrd\n        if: matrix.os == 'ubuntu-latest'"));
  assert.ok(steps.includes("run: cargo clippy --locked -p styrd --all-targets -- -D warnings"));
  assert.ok(steps.includes(`run: '"$BASH" tools/test-server-windows.test.sh'\n        if: matrix.os == 'windows-latest'`));
  assert.ok(steps.includes(`run: '"$BASH" tools/test-server.sh'`));
});

test("the Windows cancellation probe keeps the Git Bash selected by Actions", () => {
  const probe = readFileSync("tools/test-server-windows.test.sh", "utf8");
  assert.ok(probe.split(/\r?\n/).includes('    "$BASH" tools/test-server.sh </dev/null >"$scratch/log" 2>&1 &'));
});

test("the Windows cancellation probe accepts every platform name Git Bash has used", () => {
  const guard = readFileSync("tools/test-server-windows.test.sh", "utf8").split(/\r?\n/).find((line) => line.startsWith("[["));
  assert.ok(guard);
  // Git for Windows 2.56.1 builds Bash as cygwin. Earlier versions said msys.
  for (const [host, status] of [["msys", 0], ["cygwin", 0], ["linux-gnu", 1], ["darwin25", 1]]) {
    const run = spawnSync("bash", ["-c", `OSTYPE=$1; ${guard}`, "guard", host], { encoding: "utf8" });
    assert.equal(run.status, status, host);
    if (status) assert.match(run.stderr, new RegExp(`not ${host}`));
  }
});

test("the workshop runner requests all five committed probes", () => {
  const runner = readFileSync("tools/browser-probes.sh", "utf8");
  assert.ok(runner.includes('node --input-type=module - "$1" "$scratch" ' + probes.join(" ")));
  for (const file of ["tools/probe-timeout.py", "tests/probe-result.cjs"]) assert.ok(readFileSync(file, "utf8").length);
  for (const name of probes) assert.ok(readFileSync("tests/" + name + ".test.cjs", "utf8").includes("probe-result.cjs"));
});

test("Windows packaging waits only for the window and both server matrix jobs", () => {
  const { settings } = requiredJob("installer");
  assert.match(settings, /^    needs: \[window, server\]$/m);
  const server = requiredJob("server");
  assert.match(server.settings, /^      matrix:\n        os: \[ubuntu-latest, windows-latest\]\n    runs-on:/m);
  for (const job of [server, requiredJob("window")]) {
    assert.doesNotMatch(job.settings, /^    ['"]?needs['"]?\s*:/m, "Keep packaging independent of the macOS queue");
  }
});

test("macOS independently requires the locked server tests for the same checkout", () => {
  const { settings, steps } = requiredJob("macos");
  assert.match(settings, /^    runs-on: macos-latest$/m);
  assert.doesNotMatch(settings, /^    ['"]?needs['"]?\s*:/m);
  assert.ok(steps.includes("run: bash tools/test-server.sh"), "Require the full macOS server suite");
});

test("the installer requires shell, startup and shutdown tests before upload", () => {
  // GitHub's built-in bash shell stops on the first failure, including the first probe in the loop.
  assert.match(workflow, /^defaults:\n  run:\n    shell: bash$/m);
  const { settings, steps } = requiredJob("installer");
  assert.match(settings, /^    runs-on: windows-latest$/m);
  assert.ok(steps.includes("run: npm ci --prefix app"));
  const build = steps.indexOf(`run: '"$BASH" build.sh'`);
  const shellTest = steps.indexOf("run: cargo test --release --locked -p styr --features tauri/custom-protocol");
  const lifecycle = steps.indexOf(`run: |
          set -euo pipefail
          for probe in startup_test::simultaneous_starts quit_tests::two_real_servers_in_a_row_on_one_port_are_both_stopped; do
            cargo test --release --locked -p styr --features tauri/custom-protocol --bin styr "$probe" -- --ignored --exact --format pretty | tee target/probe.log
            grep -F 'test result: ok. 1 passed;' target/probe.log
          done`);
  const uploads = steps.filter(step => /(?:^|\n +)uses: actions\/upload-artifact@/.test(step));
  assert.ok(build >= 0 && shellTest === build + 1, "Test the shell right after the build");
  assert.equal(lifecycle, shellTest + 1, "Require one pass each for simultaneous startup and same-port shutdown");
  assert.equal(uploads.length, 1, "Require a single installer upload");
  assert.equal(steps.indexOf(uploads[0]), lifecycle + 1, "Upload only after both lifecycle probes");
  assert.doesNotMatch(uploads[0], /^\s*['"]?(?:if|continue-on-error)['"]?\s*:/m, "Do not upload after a failure");
});

test("both Windows lifecycle probes copy the target-specific server used by the installer", () => {
  const { bundle } = JSON.parse(readFileSync("shell/tauri.conf.json", "utf8"));
  assert.ok(bundle.externalBin.includes("bin/styrd"));
  const probe = readFileSync("shell/src/startup_test.rs", "utf8");
  assert.ok(probe.includes('concat!("bin/styrd-", env!("TAURI_ENV_TARGET_TRIPLE"), ".exe")'), "Use the packaged sidecar");
  assert.match(probe, /fn run_probe\([\s\S]*?copy_server\(dir\)\?/);
  const main = readFileSync("shell/src/main.rs", "utf8");
  const quit = main.split("fn two_real_servers_in_a_row_on_one_port_are_both_stopped()")[1]?.split("\n    }")[0];
  assert.ok(quit, "Missing same-port shutdown probe");
  assert.match(quit, /#\[cfg\(windows\)\]\s*let styrd = startup_test::copy_server\(&home\.dir\)/);
  assert.doesNotMatch(quit, /"styrd\.exe"/, "Do not infer the Windows server location from the test executable");
  assert.doesNotMatch(probe, /bin\.join\("styrd\.exe"\)/);
});

test("pull requests and integration pushes run the whole workflow without path filters", () => {
  assert.equal(workflow.split("\npermissions:")[0], `name: styr
on:
  push:
    branches: [main, codex/styr-english-38a0]
  pull_request:
  workflow_dispatch:`);
});
