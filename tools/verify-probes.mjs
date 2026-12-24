// Validate the current checkout and the complete matrix independently of the shell's probe list.
import { execFileSync, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";

const [sha, cwd, ...probes] = process.argv.slice(2);
const run = randomUUID();
const expected = new Set(["window", "read-thread", "approval-style", "take-back", "reply-redraw"]);
const engines = ["firefox", "chrome", "webkit"];

function fail(message, code = 1) {
  console.error(message);
  process.exit(code);
}

function checkHead() {
  const head = execFileSync("git", ["rev-parse", "--verify", "HEAD"], { encoding: "utf8" }).trim();
  if (sha !== head) fail("The checkout does not match the reviewed commit", 2);
}

checkHead();
for (const probe of probes) {
  if (!expected.delete(probe)) fail("Unexpected or repeated probe: " + probe);
  console.log("Running", probe);
  const child = spawnSync(process.execPath, ["tests/" + probe + ".test.cjs"], {
    cwd,
    env: { ...process.env, PROBE_SHA: sha, PROBE_RUN: run },
    stdio: ["ignore", "pipe", "inherit"],
    encoding: "utf8",
  });
  if (child.error) throw child.error;
  process.stdout.write(child.stdout);
  if (child.status !== 0) fail(probe + " failed", child.status ?? 1);

  const missing = new Set(engines.map(engine => `PROBE_OK ${probe} ${engine} ${sha} ${run}`));
  for (const line of child.stdout.split(/\r?\n/)) {
    if (/^\s*PROBE_OK\b/.test(line) && !missing.delete(line)) fail(probe + " reported a stale, duplicate or unexpected result");
  }
  if (missing.size) fail("Missing results: " + [...missing].join(", "));
}
if (expected.size) fail("Missing probes: " + [...expected].join(", "));
checkHead();
console.log(`All five browser probes passed for ${sha} (15 results, run ${run})`);
