import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";

const workflow = readFileSync(".github/workflows/styr.yml", "utf8");
const json = path => JSON.parse(readFileSync(path, "utf8"));

test("Windows packaging works from this checkout", () => {
  for (const match of workflow.matchAll(/(?:working-directory|cache-dependency-path): ([^,}\s]+)/g)) {
    assert.ok(existsSync(match[1]), "Missing path " + match[1]);
  }
  assert.match(workflow, /path: target\/release\/bundle\/nsis\/\*\.exe/);
  assert.match(workflow, /if-no-files-found: error/);
  assert.match(workflow, /installer:\s+needs: \[window, server\]/);
  assert.doesNotMatch(workflow.match(/\n  server:[\s\S]*?(?=\n  \w)/)[0], /macos/);
});

test("one version for the window, installer and server", () => {
  const version = json("shell/tauri.conf.json").version;
  assert.equal(json("app/package.json").version, version);
  assert.equal(json("app/package-lock.json").packages[""].version, version);
  assert.equal(readFileSync("Cargo.toml", "utf8").match(/^version = "([^"]+)"/m)[1], version);
});

test("the native folder button is registered and allowed only for a local folder", () => {
  assert.match(readFileSync("shell/build.rs", "utf8"), /"open_folder"/);
  assert.ok(json("shell/capabilities/window.json").permissions.includes("allow-open-folder"));
  assert.match(readFileSync("app/src/parts/Thread.svelte", "utf8"), /canPickFolder && !sshFolder\(thread.cwd\)/);
});

test("an isolated shutdown cannot target the installed window", () => {
  assert.match(readFileSync("shell/src/main.rs", "utf8"), /if std::env::var_os\("STYR_HOME"\).is_none\(\) \{\s*close_windows\(\);/);
});

test("the Windows installer uses English", () => {
  const nsis = json("shell/tauri.conf.json").bundle.windows.nsis;
  assert.deepEqual(nsis.languages, ["English"]);
});
