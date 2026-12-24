import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8").replaceAll("\r\n", "\n");

// Check whole steps so an extra condition or error override cannot hide below a required command.
function requiredJob(name) {
  const jobs = workflow.split(/^jobs:\n/m)[1];
  const job = jobs?.split(/^  (?=[\w-]+:\n)/m).find(block => block.startsWith(name + ":\n"));
  assert.ok(job, "Missing job " + name);
  const [settings, ...steps] = job.split(/^      - /m);
  assert.doesNotMatch(settings, /^    (?:if|continue-on-error|defaults)\s*:/m, name + " must keep the workflow failure rules");
  return { settings, steps: steps.map(step => step.trimEnd()) };
}

test("the window job requires preview rollback and the build dependency audit", () => {
  const { steps } = requiredJob("window");
  assert.ok(steps.includes("run: python3 tools/preview/switch.test.py"), "Require preview rollback");
  assert.ok(steps.includes("run: npm audit --prefix app --include=dev --audit-level=high"), "Require npm audit");
});

test("Windows packaging waits only for the window and both server matrix jobs", () => {
  const { settings } = requiredJob("installer");
  assert.match(settings, /^    needs: \[window, server\]$/m);
  const server = requiredJob("server");
  assert.match(server.settings, /^        os: \[ubuntu-latest, windows-latest\]$/m);
  for (const job of [server, requiredJob("window")]) {
    assert.doesNotMatch(job.settings, /^    needs\s*:/m, "Keep packaging independent of the macOS queue");
  }
});

test("macOS independently requires the locked server tests for the same checkout", () => {
  const { settings, steps } = requiredJob("macos");
  assert.match(settings, /^    runs-on: macos-latest$/m);
  assert.doesNotMatch(settings, /^    needs\s*:/m);
  assert.match(steps[0], /^uses: actions\/checkout@[a-f0-9]{40}(?: #.*)?\n        with: \{ persist-credentials: false \}$/);
  assert.ok(steps.includes("run: cargo test --locked -p styrd"), "Require the full macOS server suite");
});

test("the installer requires shell, startup and shutdown tests before upload", () => {
  // GitHub's built-in bash shell stops on the first failure, including the first probe in the loop.
  assert.match(workflow, /^defaults:\n  run:\n    shell: bash$/m);
  const { steps } = requiredJob("installer");
  const build = steps.indexOf("run: bash build.sh");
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
  assert.doesNotMatch(uploads[0], /^\s*(?:if|continue-on-error)\s*:/m, "Do not upload after a failure");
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

test("pushes to the integration branch run CI without a manual dispatch", () => {
  assert.match(workflow, /^  push:\n    branches: \[main, codex\/styr-english-38a0\]$/m);
});
