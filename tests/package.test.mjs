import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { globSync, readFileSync, existsSync } from "node:fs";

const workflow = readFileSync(".github/workflows/styr.yml", "utf8");
const json = path => JSON.parse(readFileSync(path, "utf8"));

test("Windows packaging works from this checkout", () => {
  for (const match of workflow.matchAll(/(?:working-directory|cache-dependency-path): ([^,}\s]+)/g)) {
    assert.ok(existsSync(match[1]), "Missing path " + match[1]);
  }
  assert.match(workflow, /path: target\/release\/bundle\/nsis\/\*\.exe/);
  assert.match(workflow, /if-no-files-found: error/);
});

test("one version for the window, installer and server", () => {
  const version = json("shell/tauri.conf.json").version;
  assert.equal(json("app/package.json").version, version);
  assert.equal(json("app/package-lock.json").packages[""].version, version);
  assert.equal(readFileSync("Cargo.toml", "utf8").match(/^version = "([^"]+)"/m)[1], version);
});

test("the server uses futures only in its tests", () => {
  const manifest = readFileSync("server/Cargo.toml", "utf8").replace(/\r\n/g, "\n");
  const section = name => manifest.split(`[${name}]\n`)[1].split("\n[")[0];
  assert.doesNotMatch(section("dependencies"), /^futures\b/m);
  assert.match(section("dev-dependencies"), /^futures\b/m);
});

test("the window leaves out Tauri's asset compression and keeps its other default features", () => {
  const tauri = readFileSync("shell/Cargo.toml", "utf8").match(/^tauri = .*$/m)[0];
  assert.match(tauri, /default-features = false/);
  assert.deepEqual(tauri.match(/ features = \[([^\]]*)\]/)[1].match(/[\w-]+/g).sort(), ["common-controls-v6", "dbus", "dynamic-acl", "wry", "x11"]);
  assert.doesNotMatch(readFileSync("Cargo.lock", "utf8"), /^name = "brotli/m);
});

test("nothing else in the workspace turns on Tauri features", () => {
  // Cargo reads every section, also per platform. With --no-deps it needs no network or downloaded packages.
  const { packages } = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--offline", "--locked", "--format-version", "1"], { encoding: "utf8" }));
  const uses = packages.flatMap(p => p.dependencies.filter(d => d.name === "tauri").map(d => `${p.name} ${d.kind ?? "normal"} ${d.target ?? "everywhere"}`));
  assert.deepEqual(uses, ["styr normal everywhere"], "Declare Tauri once, in the shell's ordinary dependencies");
  const extra = packages.flatMap(p => Object.values(p.features).flat()).filter(f => /^tauri\??\//.test(f));
  assert.deepEqual(extra, [], "Name Tauri's features on its dependency line, not under [features]");
});

test("the locked Tauri version is the one whose defaults were reviewed", () => {
  // The shell's own test holds the version, but runs only after the Windows build.
  const reviewed = readFileSync("shell/src/main.rs", "utf8")
    .match(/^#\[test\]\s+fn tauri_defaults_reviewed_for_the_linked_version\(\) \{\s+assert_eq!\(\s*tauri::VERSION,\s*"([^"]+)"/m)?.[1];
  assert.ok(reviewed, "Missing or ignored review of Tauri's defaults in shell/src/main.rs");
  const locked = [...readFileSync("Cargo.lock", "utf8").matchAll(/^name = "tauri"\r?\nversion = "([^"]+)"/gm)].map(m => m[1]);
  assert.deepEqual(locked, [reviewed], "Review Tauri's default features before changing its version");
});

test("the native folder button is registered and allowed only for a local folder", () => {
  assert.match(readFileSync("shell/build.rs", "utf8"), /"open_folder"/);
  assert.ok(json("shell/capabilities/window.json").permissions.includes("allow-open-folder"));
  assert.match(readFileSync("app/src/parts/Thread.svelte", "utf8"), /canPickFolder && !sshFolder\(thread.cwd\)/);
});

test("no button for dictation, and no made-up speech, before there is a real source", () => {
  assert.match(readFileSync("app/src/lib/speechSource.ts", "utf8"), /^export const source: SpeechSource \| null = null;$/m);
  for (const file of globSync("{app/src/**/*.{ts,svelte},app/*.{ts,js,html},shell/**/*.{rs,json},build.sh}")) {
    assert.doesNotMatch(readFileSync(file, "utf8"), /pretend-speech/, file);
  }
});

test("an isolated shutdown cannot target the installed window", () => {
  assert.match(readFileSync("shell/src/main.rs", "utf8"), /if std::env::var_os\("STYR_HOME"\).is_none\(\) \{\s*close_windows\(\);/);
});

test("the Windows installer uses English", () => {
  const nsis = json("shell/tauri.conf.json").bundle.windows.nsis;
  assert.deepEqual(nsis.languages, ["English"]);
});

test("the installer stops if it cannot confirm the server has stopped", () => {
  const code = readFileSync("shell/installer.nsh", "utf8").replace(/\r\n/g, "\n").replace(/^\s*;.*$/gm, "");
  const macro = name => code.match(new RegExp(`!macro ${name}\\n([\\s\\S]*?)!macroend`))?.[1] ?? "";
  // Installing and uninstalling go through the same check, and nothing else runs the program.
  for (const hook of ["NSIS_HOOK_PREINSTALL", "NSIS_HOOK_PREUNINSTALL"]) {
    assert.equal(macro(hook).trim(), "!insertmacro STOP_STYR_SERVER", hook);
  }
  assert.equal(code.match(/nsExec::/g).length, 1);
  const stop = macro("STOP_STYR_SERVER");
  // A clean install has no program to ask. Otherwise the answer is read, also when it is "error" or "timeout".
  assert.match(
    stop,
    /StrCpy \$0 0\s+\$\{If\} \$\{FileExists\} "\$INSTDIR\\styr\.exe"\s+nsExec::Exec \/TIMEOUT=\d+ '"\$INSTDIR\\styr\.exe" --quit'\s+Pop \$0\s+\$\{EndIf\}/,
  );
  // Older versions say 0 too early, so the server's file is tried as well before going on.
  assert.match(stop, /\$\{If\} \$0 == 0\s+\$\{AndIf\} \$\{FileExists\} "\$INSTDIR\\styrd\.exe"\s+ClearErrors\s+FileOpen \$0 "\$INSTDIR\\styrd\.exe" a/);
  assert.equal(stop.match(/\$\{ExitDo\}/g).length, 1);
  assert.match(stop, /\$\{If\} \$0 == 0\s+\$\{ExitDo\}/);
  // Only a person is asked. Silent and passive runs stop by themselves.
  assert.match(stop, /\$\{If\} \$\{Silent\}[\s\S]*?Abort\s+\$\{ElseIf\} \$PassiveMode = 1\s+Abort [\s\S]*?\$\{ElseIfNot\} \$\{Cmd\} `MessageBox MB_RETRYCANCEL/);
  const message = code.match(/^!define STYR_NOT_STOPPED "([^"]+)"/m)?.[1] ?? "";
  assert.doesNotMatch(message, /left as they are|unchanged|untouched/i);
  assert.match(message, /^Could not confirm that the Styr server has stopped\. Close Styr, wait a moment and try again\./);
});
