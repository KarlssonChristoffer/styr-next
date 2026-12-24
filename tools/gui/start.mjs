// `node tools/gui.mjs`: everything needed to change the window and see it at once, until Ctrl+C.
import { spawnSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { gallery } from "./scenes.mjs";
import { build, packages, root, scratch, stopLeftover, trouble } from "./servers.mjs";
import { serve } from "./window.mjs";

const read = file => { try { return readFileSync(file, "utf8").trim(); } catch { return ""; } };

/** Whether the window has light colours to show. */
export function hasLight(app = path.join(root, "app")) {
  const files = readdirSync(path.join(app, "src"), { recursive: true }).filter(name => /\.(css|svelte|ts)$/.test(name) && !name.endsWith(".test.ts"));
  return files.some(name => /prefers-color-scheme|light-dark\(/.test(readFileSync(path.join(app, "src", name), "utf8")));
}

/** Stops what an earlier start left behind when it was cut off, and clears its data. */
export async function sweep(home) {
  if (!existsSync(home)) return;
  for (const name of readdirSync(home)) await stopLeftover(path.join(home, name, "data"));
  try {
    rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch (error) {
    throw trouble(`The example data from last time is still in use: ${home}\nClose what uses it, and run the same command again. (${error.code})`);
  }
}

/** An address that is open already, when this worktree has been started and still runs. */
async function already(key) {
  const port = Number(read(path.join(scratch, "port")));
  if (!port || !key) return;
  const alive = await fetch(`http://127.0.0.1:${port}/gui/list`, { method: "POST", headers: { "x-gui-key": key }, signal: AbortSignal.timeout(3000) }).catch(() => null);
  if (alive?.ok) return `http://127.0.0.1:${port}/gui#key=${key}`;
}

export default async function start(args) {
  if (args.length) throw trouble(`Unknown option ${args[0]}. The command takes none.`);
  const began = performance.now();
  mkdirSync(scratch, { recursive: true });
  // The same key as last time, so a page that is still open goes on working. Only this user can read it.
  const keyFile = path.join(scratch, "key");
  let key = read(keyFile);
  const running = await already(key);
  if (running) {
    console.log(`\nAlready running here. Open:\n\n  ${running}\n`);
    return;
  }
  if (!/^[a-f0-9]{64}$/.test(key)) writeFileSync(keyFile, key = randomBytes(32).toString("hex"), { mode: 0o600 });
  chmodSync(keyFile, 0o600);

  await packages();
  const programs = await build();
  const home = path.join(scratch, "data");
  await sweep(home);
  mkdirSync(home, { recursive: true });

  let examples, page, stopping;
  const branch = spawnSync("git", ["branch", "--show-current"], { cwd: root, encoding: "utf8", windowsHide: true }).stdout?.trim() || path.basename(root);
  const actions = {
    list: () => ({ scenes: examples.list.map(({ id, name }) => ({ id, name })), branch, light: hasLight() }),
    go: ({ scene }) => examples.go(scene),
    unplug: () => examples.unplug(),
  };
  const stop = async status => {
    if (stopping) return;
    stopping = true;
    console.log("\nStopping…");
    // Pages that are open would otherwise keep Vite waiting.
    page?.vite.httpServer?.closeAllConnections?.();
    await Promise.allSettled([examples?.close(), page?.vite.close()]);
    rmSync(path.join(scratch, "port"), { force: true });
    process.exit(status);
  };
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(signal, () => void stop(0));
  try {
    // Usually the same port for the same folder, and another for the next one.
    const wanted = 14_300 + createHash("sha256").update(root).digest().readUInt16BE(0) % 600;
    page = await serve({ wanted, key, actions });
    examples = gallery({ programs, home, origin: page.origin });
    await examples.open();
  } catch (error) {
    if (!stopping) console.error(`\n${error.friendly ? error.message : error.stack}`);
    return stop(1);
  }
  writeFileSync(path.join(scratch, "port"), String(page.port));
  console.log(`\nReady in ${((performance.now() - began) / 1000).toFixed(1)} s. Open:\n\n  ${page.origin}/gui#key=${key}\n\nSave a file in app/src and it shows at once. Keep the address to yourself. Ctrl+C stops everything.`);
}
