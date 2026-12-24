// Serves the window with live reload, and the page around it that jumps between the examples. Only `tools/gui.mjs` adds this to
// Vite, so nothing here can end up in the program.
import { spawnSync } from "node:child_process";
import { timingSafeEqual } from "node:crypto";
import { cpSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync } from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { root, trouble } from "./servers.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const FILES = { "/gui": ["page.html", "text/html"], "/gui/page.js": ["page.js", "text/javascript"], "/gui/page.css": ["page.css", "text/css"] };
const slashes = file => file.replaceAll("\\", "/");

function same(given, key) {
  const [a, b] = [Buffer.from(String(given ?? "")), Buffer.from(key)];
  return a.length === b.length && timingSafeEqual(a, b);
}

/** `actions` are what the page may ask for. Every call shows `key`, since the answer holds the key to a server. */
function around(key, actions) {
  let port = 0;
  return {
    name: "styr-gui",
    // After the Svelte plugin, which finds out what a saved file really changed.
    enforce: "post",
    transformIndexHtml: {
      order: "pre",
      // Before the window's own code, so what it does is ready when the window starts.
      handler: html => html.replace("<script", `<script type="module" src="/@fs/${slashes(path.join(here, "inside.js")).replace(/^\//, "")}"></script>\n    <script`),
    },
    hotUpdate: {
      order: "post",
      handler({ file, modules }) {
        if (this.environment.name !== "client" || !file.endsWith(".svelte")) return;
        // A file put back as it was before a mistake changes nothing. Say so anyway, or the notice about the mistake stays.
        if (!modules.length) return void this.environment.hot.send({ type: "update", updates: [] });
        // App.svelte opens the line to the server when it starts. Swapping it in place would open one more each time.
        if (path.basename(file) !== "App.svelte") return;
        if (modules.every(m => m.type === "css" || m.url.includes("type=style"))) return;
        this.environment.hot.send({ type: "full-reload" });
        return [];
      },
    },
    configureServer(vite) {
      vite.httpServer.once("listening", () => (port = vite.httpServer.address().port));
      vite.middlewares.use(async (request, response, next) => {
        const { pathname } = new URL(request.url, "http://127.0.0.1");
        if (pathname !== "/gui" && !pathname.startsWith("/gui/")) return next();
        const answer = (status, type, body) => {
          response.writeHead(status, { "content-type": `${type}; charset=utf-8`, "cache-control": "no-store", "referrer-policy": "no-referrer", "x-content-type-options": "nosniff" });
          response.end(body);
        };
        const say = (status, body) => answer(status, "application/json", JSON.stringify(body));
        const { host, origin } = request.headers;
        if (host !== `127.0.0.1:${port}` || (origin && origin !== `http://${host}`)) return say(403, { error: "not from here" });
        const file = FILES[pathname];
        if (file && request.method === "GET") return answer(200, file[1], readFileSync(path.join(here, file[0])));
        const name = pathname.slice("/gui/".length);
        if (request.method !== "POST" || !Object.hasOwn(actions, name)) return say(404, { error: "no such page" });
        if (!same(request.headers["x-gui-key"], key)) return say(401, { error: "This address belongs to an earlier start. Open the one in the terminal." });
        try {
          let body = "";
          for await (const part of request) {
            body += part;
            if (body.length > 4096) return say(413, { error: "too much" });
          }
          say(200, (await actions[name](JSON.parse(body || "{}"))) ?? {});
        } catch (error) {
          say(500, { error: error.message });
        }
      });
    },
  };
}

/** The window as it is now, or as it was in a commit, in a folder of its own. It borrows the packages that are installed. */
export function copyWindow(folder, commit) {
  const app = path.join(folder, "app");
  mkdirSync(folder, { recursive: true });
  if (commit) {
    // An index of its own, so nothing changes in the one the user has.
    const env = { ...process.env, GIT_INDEX_FILE: path.join(folder, "index") };
    const git = (...args) => {
      const run = spawnSync("git", args, { cwd: root, env, encoding: "utf8", windowsHide: true });
      if (run.status !== 0) throw trouble(`Could not read the window from ${commit}. ${run.stderr.trim()}`);
    };
    git("read-tree", commit);
    git("checkout-index", "--all", `--prefix=${slashes(folder)}/`);
    rmSync(path.join(folder, "index"), { force: true });
  } else {
    cpSync(path.join(root, "app"), app, { recursive: true, filter: from => !["node_modules", "dist"].includes(path.basename(from)) });
  }
  // A junction needs no special rights on Windows. Elsewhere the kind is ignored.
  symlinkSync(realpathSync(path.join(root, "app/node_modules")), path.join(app, "node_modules"), "junction");
  return app;
}

const vite = app => import(pathToFileURL(path.join(realpathSync(path.join(app, "node_modules")), "vite/dist/node/index.js")));

/** Tries `listen` on one port after another, since another program can have any of them. */
async function onFreePort(wanted, listen) {
  for (let port = wanted; port < wanted + 50; port++) {
    try {
      return { ...await listen(port), port, origin: `http://127.0.0.1:${port}` };
    } catch (error) {
      // Taken by another program, or kept by Windows for its own use.
      if (!/EADDRINUSE|EACCES|already in use/.test(`${error.code} ${error.message}`)) throw error;
    }
  }
  throw trouble(`No free port between ${wanted} and ${wanted + 49}.`);
}

/** The window as it is shipped, built into `outDir` and shown from there. Nothing from here is in it. */
export async function shipped({ app = path.join(root, "app"), outDir, wanted }) {
  const { build, preview } = await vite(app);
  const settings = { root: app, configFile: path.join(app, "vite.config.ts"), logLevel: "warn", build: { outDir, emptyOutDir: true } };
  await build(settings);
  return onFreePort(wanted, async port => ({ page: await preview({ ...settings, preview: { host: "127.0.0.1", port, strictPort: true, open: false } }) }));
}

/**
 * Starts Vite on a free port, near `wanted` so the address is usually the same as last time. `app` can be an older copy of the
 * window. The settings are its own, except where it listens.
 */
export async function serve({ app = path.join(root, "app"), wanted, key, actions, cacheDir }) {
  const packages = realpathSync(path.join(app, "node_modules"));
  const { createServer } = await vite(app);
  return onFreePort(wanted, async port => {
    const page = await createServer({
      root: app, configFile: path.join(app, "vite.config.ts"), logLevel: "warn", ...(cacheDir ? { cacheDir } : {}),
      plugins: [around(key, actions)],
      server: { host: "127.0.0.1", port, strictPort: true, open: false, fs: { allow: [app, realpathSync(app), packages, here, realpathSync(here)] } },
    });
    try {
      await page.listen();
    } catch (error) {
      await page.close();
      throw error;
    }
    return { page };
  });
}
