import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

test("the window job includes build dependencies in npm audit", () => {
  const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8");
  const job = workflow.match(/^  window:\s*\n[\s\S]*?(?=^  \w)/m)?.[0];
  assert.ok(job && /^ +- run: npm audit --prefix app --include=dev --audit-level=high$/m.test(job));
});

test("the installer job tests the Windows shell between the build and the upload", () => {
  const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  const job = workflow.match(/^  installer:\n[\s\S]*?(?=^  \w|(?![\s\S]))/m)?.[0];
  assert.ok(job, "Missing installer job");
  const [settings, ...steps] = job.split(/^      - /m);
  const at = step => steps.findIndex(s => s.trimEnd() === step);
  const build = at("run: bash build.sh");
  const shellTest = at("run: cargo test --release --locked -p styr");
  const startup = at(`run: |
          set -o pipefail
          cargo test --release --locked -p styr --bin styr startup_test::simultaneous_starts -- --ignored --exact --format pretty | tee target/startup.log
          grep -F 'test result: ok. 1 passed;' target/startup.log`);
  const upload = steps.findIndex(s => s.startsWith("uses: actions/upload-artifact@"));
  assert.ok(build >= 0 && shellTest === build + 1, "Test the shell right after the build");
  assert.equal(startup, shellTest + 1, "Run the ignored startup test and require one pass");
  assert.equal(upload, startup + 1, "Upload only after the startup test");
  // A failed step stops the job only while nothing tells it to carry on.
  assert.doesNotMatch(settings + steps.slice(build).join(""), /^\s*(if|continue-on-error):/m);
});

test("the startup probe copies the target-specific server used by the installer", () => {
  const { bundle } = JSON.parse(readFileSync("shell/tauri.conf.json", "utf8"));
  assert.ok(bundle.externalBin.includes("bin/styrd"));
  const probe = readFileSync("shell/src/startup_test.rs", "utf8");
  assert.ok(probe.includes('concat!("bin/styrd-", env!("TAURI_ENV_TARGET_TRIPLE"), ".exe")'), "Use the packaged sidecar");
  assert.doesNotMatch(probe, /bin\.join\("styrd\.exe"\)/);
});

test("Linux, Windows and macOS require the overlapping server suite", () => {
  const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8").replaceAll("\r\n", "\n");
  for (const [name, script] of [["window", "test-server.test.sh"], ["server", "test-server.sh"], ["macos", "test-server.sh"]]) {
    const job = workflow.split(/^  (?=[\w-]+:\n)/m).find(block => block.startsWith(name + ":\n"));
    const steps = job?.split(/^      - /m).slice(1).map(step => step.trimEnd());
    assert.ok(steps?.includes("run: bash tools/" + script), name + " requires " + script);
  }
});
