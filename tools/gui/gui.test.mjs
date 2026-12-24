// What `node tools/gui.mjs` promises that needs neither a browser nor Rust. The rest is in reload.test.mjs and `gui.mjs check`.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { scenes } from "./scenes.mjs";
import { fingerprint, root } from "./servers.mjs";
import { serve, shipped } from "./window.mjs";

const home = mkdtempSync(path.join(tmpdir(), "styr gui Å-"));
// Vite can still write to its cache for a moment after it is closed.
process.on("exit", () => rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 }));
const KEY = "b".repeat(64);
const everything = folder => readdirSync(folder, { recursive: true, withFileTypes: true }).filter(entry => entry.isFile()).map(entry => path.join(entry.parentPath, entry.name));

/** Fetch would set some of these headers itself. */
const ask = (port, route, { method = "GET", ...headers } = {}) => new Promise((done, failed) => {
  http.request({ host: "127.0.0.1", port, path: route, method, headers }, response => {
    let body = "";
    response.on("data", part => (body += part)).on("end", () => done({ status: response.statusCode, body, headers: response.headers }));
  }).on("error", failed).end();
});
async function whileServed(work) {
  const served = await serve({ wanted: 15_700, key: KEY, cacheDir: path.join(home, "vite"), actions: { list: () => ({ scenes: [] }) } });
  try { await work(served); } finally {
    served.page.httpServer.closeAllConnections();
    await served.page.close();
  }
}

test("every example has a name of its own and an agent that knows its part", () => {
  const { list, steps } = scenes();
  assert.equal(new Set(list.map(s => s.id)).size, list.length);
  assert.equal(new Set(list.map(s => s.name)).size, list.length);
  // What must be possible to judge without having to provoke it.
  for (const id of ["empty", "first", "thinking", "writing", "tools", "command", "question", "questions", "permission", "plan", "error", "offline", "queued", "failed", "pictures", "names", "many", "archived"]) {
    assert.ok(list.some(s => s.id === id), id);
  }
  for (const scene of list.filter(s => s.text)) assert.ok(steps[scene.text]?.length, `Nothing is played for "${scene.id}"`);
});

test("a server is built again when its code changes, but not for other line endings", () => {
  const copy = path.join(home, "source");
  mkdirSync(path.join(copy, "server", "src"), { recursive: true });
  for (const name of ["Cargo.toml", "Cargo.lock"]) cpSync(path.join(root, name), path.join(copy, name));
  const file = path.join(copy, "server", "src", "main.rs");
  const of = source => { writeFileSync(file, source); return fingerprint(copy); };
  const first = of("fn main() {\n}\n");
  assert.equal(of("fn main() {\r\n}\r\n"), first);
  assert.notEqual(of("fn main() {\n    run();\n}\n"), first);
});

test("the examples are handed out only to the page itself and only with the key", () => whileServed(async ({ port, origin }) => {
  const host = `127.0.0.1:${port}`;
  const list = headers => ask(port, "/gui/list", { method: "POST", host, ...headers }).then(r => r.status);
  assert.equal(await list({ "x-gui-key": KEY, origin }), 200);
  assert.equal(await list({ origin }), 401);
  assert.equal(await list({ origin, "x-gui-key": "c".repeat(64) }), 401);
  assert.equal(await list({ origin: "http://example.com", "x-gui-key": KEY }), 403);
  assert.equal(await list({ host: `localhost:${port}`, "x-gui-key": KEY }), 403);
  assert.equal((await ask(port, "/gui/constructor", { method: "POST", host, "x-gui-key": KEY })).status, 404);
  const page = await ask(port, "/gui", { host });
  assert.equal(page.status, 200);
  assert.equal(page.body.includes(KEY), false);
}));

test("a port that is taken is left alone", () => whileServed(first => whileServed(async second => {
  assert.notEqual(second.port, first.port);
  assert.equal((await ask(first.port, "/gui", { host: `127.0.0.1:${first.port}` })).status, 200);
})));

test("nothing of this is in the program", async () => {
  const marks = /tools\/gui|x-gui-key|styr-gui|FAKE_SCENES/;
  const outDir = path.join(home, "dist");
  const built = await shipped({ outDir, wanted: 15_750 });
  try {
    const { body } = await ask(built.port, "/", { host: `127.0.0.1:${built.port}` });
    assert.match(body, /<script/);
    assert.doesNotMatch(body, marks);
  } finally {
    built.page.httpServer.closeAllConnections();
    await built.page.close();
  }
  const files = everything(outDir);
  assert.ok(files.some(file => file.endsWith(".js")));
  // The window and the shell do not know that this exists either.
  const source = [...everything(path.join(root, "app/src")), ...everything(path.join(root, "shell/src")), path.join(root, "app/vite.config.ts"), path.join(root, "app/index.html"), path.join(root, "build.sh")];
  assert.deepEqual([...files, ...source].filter(file => marks.test(readFileSync(file, "utf8"))), []);
  // With it, the same page is changed. Otherwise the check above would prove nothing.
  await whileServed(async ({ port }) => assert.match((await ask(port, "/", { host: `127.0.0.1:${port}` })).body, /tools\/gui\/inside\.js/));
});

test("a mistake in the command gets an answer, not a stack", () => {
  const run = (...args) => spawnSync(process.execPath, [path.join(root, "tools/gui.mjs"), ...args], { encoding: "utf8" });
  for (const [args, said, status] of [[["strat"], /Unknown command "strat"/, 2], [["start", "--port"], /Unknown option --port/, 1], [["check", "--fast"], /Unknown option --fast/, 1]]) {
    const { stderr, status: code } = run(...args);
    assert.match(stderr, said);
    assert.doesNotMatch(stderr, /\n\s+at /);
    assert.equal(code, status);
  }
});
