// Builds and runs private Styr servers with the pretend agent. Never the installed Styr: other data, other ports, other keys.
import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, closeSync, copyFileSync, existsSync, mkdirSync, openSync, readdirSync, readFileSync, renameSync, rmSync, statSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";

export const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
/** Ignored by Git. Each worktree has its own. */
export const scratch = path.join(root, ".styr", "gui");
const exe = process.platform === "win32" ? ".exe" : "";

/** A problem the reader can do something about. */
export function trouble(message) {
  return Object.assign(new Error(message), { friendly: true });
}

// ---- Building ----

function filesIn(folder) {
  return readdirSync(folder, { withFileTypes: true }).flatMap(entry => {
    const file = path.join(folder, entry.name);
    return entry.isDirectory() ? filesIn(file) : [file];
  });
}

/** Changes when anything the server is built from does. */
export function fingerprint(from = root) {
  const hash = createHash("sha256");
  const files = [...filesIn(path.join(from, "server")), ...["Cargo.toml", "Cargo.lock"].map(name => path.join(from, name))];
  for (const file of files.sort()) {
    // Git can check out other line endings on Windows. They build the same server.
    hash.update(path.relative(from, file).replaceAll("\\", "/") + "\0" + readFileSync(file, "utf8").replaceAll("\r\n", "\n") + "\0");
  }
  return hash.digest("hex").slice(0, 16);
}

/** Shared by all worktrees of this clone, so only the first of them waits for a build. */
function shared() {
  const git = spawnSync("git", ["rev-parse", "--git-common-dir"], { cwd: root, encoding: "utf8", windowsHide: true });
  return git.status === 0 ? path.join(path.resolve(root, git.stdout.trim()), "styr-gui") : path.join(root, ".styr", "gui-build");
}

function cargo() {
  const own = path.join(process.env.CARGO_HOME || path.join(os.homedir(), ".cargo"), "bin", "cargo" + exe);
  for (const program of ["cargo", own]) {
    if (spawnSync(program, ["--version"], { windowsHide: true }).status === 0) return program;
  }
  throw trouble("Rust is missing. Styr's server is built once on this computer.\nInstall it from https://rustup.rs, open a new terminal and run the same command again."
    + (exe ? "\nOn Windows, say yes when it offers the Visual Studio C++ Build Tools." : ""));
}

export async function build(say = console.log) {
  const base = shared();
  const built = path.join(base, "servers", fingerprint());
  const programs = { styrd: path.join(built, "styrd" + exe), agent: path.join(built, "fake_claude" + exe) };
  if (existsSync(built)) {
    // Shows that it is still in use, since old ones are removed.
    utimesSync(built, new Date(), new Date());
    return programs;
  }
  const program = cargo();
  say("Building the server. This takes a minute or a few the first time, and is reused after that.");
  const target = path.join(base, "target");
  // Not the usual target folder: a server that runs cannot be replaced on Windows. Nobody debugs these, so they are small.
  const env = { ...process.env, CARGO_TARGET_DIR: target, CARGO_PROFILE_DEV_DEBUG: "0" };
  const status = await new Promise((done, failed) => {
    spawn(program, ["build", "--locked", "-p", "styrd", "--bins"], { cwd: root, env, stdio: "inherit" }).on("error", failed).on("exit", done);
  });
  if (status !== 0) {
    throw trouble("The server could not be built. The reason is above."
      + (exe ? "\nIf it says that link.exe was not found, install the Visual Studio C++ Build Tools with \"Desktop development with C++\"." : ""));
  }
  const half = `${built}.${process.pid}`;
  mkdirSync(half, { recursive: true });
  for (const file of Object.values(programs)) copyFileSync(path.join(target, "debug", path.basename(file)), path.join(half, path.basename(file)));
  try {
    renameSync(half, built);
  } catch (error) {
    rmSync(half, { recursive: true, force: true });
    // Another worktree was first with the same one.
    if (!existsSync(built)) throw error;
  }
  for (const name of readdirSync(path.dirname(built))) {
    const old = path.join(path.dirname(built), name);
    if (Date.now() - statSync(old).mtimeMs < 14 * 86_400_000) continue;
    // Windows refuses while it runs. Then it goes another day.
    try { rmSync(old, { recursive: true, force: true }); } catch {}
  }
  return programs;
}

/** What the window is built with, as the lock file says. */
export async function packages(say = console.log) {
  const lock = createHash("sha256").update(readFileSync(path.join(root, "app/package-lock.json"))).digest("hex");
  const mark = path.join(root, "app/node_modules/.styr-gui");
  const read = file => { try { return readFileSync(file, "utf8"); } catch { return ""; } };
  if (existsSync(path.join(root, "app/node_modules/vite")) && read(mark) === lock) return;
  say("Installing the window's packages.");
  // Through a shell, since npm is a script on Windows. Nothing in the command comes from outside.
  const status = await new Promise((done, failed) => {
    spawn("npm ci --no-audit --no-fund", { cwd: path.join(root, "app"), stdio: "inherit", shell: true }).on("error", failed).on("exit", done);
  });
  if (status !== 0) throw trouble("The window's packages could not be installed. The reason is above. Check the network, and that nothing else uses app/node_modules.");
  writeFileSync(mark, lock);
}

// ---- Running ----

/** Nothing from the user's own Styr, Claude Code or GitHub. The agent, Git and gh get a home of their own. */
function clean(home) {
  const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(STYR|FAKE|CLAUDE|ANTHROPIC|GH|GITHUB|GIT)(_|$)|^CLAUDECODE$/i.test(name)));
  return {
    ...env, HOME: home, USERPROFILE: home, GH_CONFIG_DIR: path.join(home, "gh"),
    GIT_CONFIG_NOSYSTEM: "1", GIT_CONFIG_GLOBAL: path.join(home, "gitconfig"), GIT_TERMINAL_PROMPT: "0",
  };
}

const text = file => { try { return readFileSync(file, "utf8").trim(); } catch { return ""; } };

async function ask({ port, token }, method, route, body, ms = 10_000) {
  const response = await fetch(`http://127.0.0.1:${port}/api/${route}`, {
    method, signal: AbortSignal.timeout(ms),
    headers: { authorization: `Bearer ${token}`, ...(body ? { "content-type": "application/json" } : {}) },
    body: body && JSON.stringify(body),
  });
  const said = await response.json().catch(() => ({}));
  if (!response.ok) throw Error(`${method} ${route}: ${said.error ?? response.status}`);
  return said;
}

/** Asks the server that holds this folder to stop, by the key only it has. Never by its number, which can belong to another program. */
export async function stopLeftover(home) {
  const left = { port: text(path.join(home, "port")), token: text(path.join(home, "token")) };
  if (!left.port || !left.token) return;
  try { await ask(left, "POST", "quit", {}, 2000); } catch { return; }
  for (let i = 0; i < 100; i++) {
    try { await ask(left, "GET", "state", undefined, 1000); } catch { return; }
    await sleep(100);
  }
}

/** One server with data of its own under `home`. `origin` is the only page it lets in. */
export function server({ programs, home, origin, scenes, env = {} }) {
  const data = path.join(home, "data");
  let child;
  let port = 0;
  let ended;
  const me = {
    home,
    get port() { return port; },
    get token() { return text(path.join(data, "token")); },
    get running() { return !!child; },
    api: (method, route, body) => ask(me, method, route, body),
    /** On the same port as last time, so that a window can find it again. */
    async start() {
      if (child) return me;
      mkdirSync(data, { recursive: true });
      chmodSync(data, 0o700);
      rmSync(path.join(data, "port"), { force: true });
      rmSync(path.join(data, "error.txt"), { force: true });
      const log = openSync(path.join(home, "log.txt"), "a");
      const mine = spawn(programs.styrd, [], {
        cwd: home, windowsHide: true, stdio: ["ignore", log, log],
        // Port 0 lets the system choose one that is free, so nothing can take it in between.
        env: { ...clean(home), STYR_HOME: data, STYR_PORT: String(port), STYR_DEV_ORIGIN: origin, STYR_CLAUDE: programs.agent, FAKE_PACE: "12", ...(scenes ? { FAKE_SCENES: scenes } : {}), ...env },
      });
      closeSync(log);
      child = mine;
      ended = new Promise(done => {
        const over = () => {
          if (child === mine) child = undefined;
          done();
        };
        mine.on("exit", over).on("error", over);
      });
      for (let i = 0; i < 400 && child; i++) {
        const given = Number(text(path.join(data, "port")));
        if (given && me.token) {
          port = given;
          try { await me.api("GET", "state"); return me; } catch { /* It opens in a moment. */ }
        }
        await sleep(25);
      }
      const why = text(path.join(data, "error.txt")) || text(path.join(home, "log.txt")).slice(-600) || "It gave no reason.";
      await me.stop();
      throw trouble(`The scratch server did not start. ${why}`);
    },
    /** Asks first, so its agents end with it. `hard` is a crash. */
    async stop(hard = false) {
      if (!child) return;
      const mine = child;
      // One that has not opened yet has no agents, and nobody to ask.
      if (hard || !port) mine.kill("SIGKILL");
      else await ask(me, "POST", "quit", {}, 3000).catch(() => {});
      await Promise.race([ended, sleep(12_000)]);
      if (child === mine) mine.kill("SIGKILL");
      await ended;
    },
  };
  return me;
}

/** A small project for the agents to stand in, so nothing shows or touches the folder Styr is developed in. */
export function project(home, name) {
  const folder = path.join(home, "projects", name);
  if (existsSync(folder)) return folder;
  mkdirSync(path.join(folder, "src"), { recursive: true });
  writeFileSync(path.join(folder, "README.md"), `# ${name}\n`);
  writeFileSync(path.join(folder, "src", "checkout.ts"), "export const label = \"Continue\";\n");
  const git = (...args) => spawnSync("git", args, { cwd: folder, env: clean(home), windowsHide: true });
  git("init", "--quiet", "--initial-branch=main");
  git("add", ".");
  git("-c", "user.name=Example", "-c", "user.email=example@example.invalid", "commit", "--quiet", "-m", "Start");
  return folder;
}
