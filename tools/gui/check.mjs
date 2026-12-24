// `node tools/gui.mjs check`: for the agent that checks a finished change to the window. See docs/GUI.md.
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { behaviour } from "./behaviour.mjs";
import { chrome } from "./browser.mjs";
import { gallery } from "./scenes.mjs";
import { build, packages, root, scratch, trouble } from "./servers.mjs";
import { hasLight, sweep } from "./start.mjs";
import { copyWindow, serve, shipped } from "./window.mjs";

const SIZES = [["wide", 1440, 900], ["narrow", 430, 800]];
const git = (...args) => {
  const run = spawnSync("git", args, { cwd: root, encoding: "utf8", windowsHide: true });
  return run.status === 0 ? run.stdout.trim() : "";
};
const read = file => { try { return readFileSync(file, "utf8").trim(); } catch { return ""; } };

/** What to compare with: the one that was named, or how it was when work on this branch began. */
function base(named) {
  if (named) return git("rev-parse", "--verify", "--quiet", `${named}^{commit}`) || fail(`There is no commit called "${named}" here. Fetch it first.`);
  const [noted, branch] = read(path.join(scratch, "base")).split(" ");
  if (noted && branch === git("branch", "--show-current") && git("merge-base", "HEAD", noted) === noted) return noted;
  for (const main of ["origin/HEAD", "origin/main", "main"]) {
    const from = git("merge-base", "HEAD", main);
    if (from) return from;
  }
  return fail("Say what to compare with, as the one who made the change wrote it: node tools/gui.mjs check --before <commit>");
}
function fail(message) { throw trouble(message); }

/** Runs a command and keeps its output, which is only of interest when it fails. */
function quiet(command, options) {
  return new Promise(done => {
    let said = "";
    const child = spawn(command, { cwd: root, shell: true, windowsHide: true, ...options });
    for (const stream of [child.stdout, child.stderr]) stream.on("data", data => (said += data));
    child.on("error", error => done({ code: 1, said: error.message })).on("exit", code => done({ code: code ?? 1, said }));
  });
}

/** Runs in the window. How long ago things happened and the folder of the examples differ each time, and would look like changes. */
export function still(home) {
  const texts = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (texts.nextNode()) {
    const text = texts.currentNode;
    // As lib/words.ts writes them: "12 s" and "1 min 5 s" for how long, "5 min" and "5 min ago" for when. Another way to write them shows.
    const same = text.data.replaceAll(home, "/examples").replace(/\b(\d+ min )?\d+ s\b/g, "0 s").replace(/^\d+ min( ago)?$/, "now");
    if (same !== text.data) text.data = same;
  }
}

/** One picture of every example in every size, from the same page as Christoffer looks at. `only` names some of the examples. */
export async function photograph({ browser, app, home, programs, wanted, folder, looks, only }) {
  mkdirSync(folder, { recursive: true });
  mkdirSync(home, { recursive: true });
  const key = "c".repeat(64);
  let examples;
  const actions = {
    list: () => ({ scenes: examples.list.map(({ id, name }) => ({ id, name })), branch: "", light: true }),
    go: ({ scene }) => examples.go(scene), unplug: () => examples.unplug(),
  };
  const served = await serve({ app, wanted, key, actions, cacheDir: path.join(home, "vite") });
  examples = gallery({ programs, home, origin: served.origin });
  const page = await browser.newPage();
  try {
    await examples.open();
    // The window says how long an agent has worked after two seconds. From here on it always does.
    await sleep(2200);
    for (const look of looks) {
      for (const [size, width, height] of SIZES) {
        await page.setViewportSize({ width: Math.max(width, 700), height: height + 100 });
        await page.goto(`${served.origin}/gui#key=${key}&scene=new`);
        await page.reload();
        await page.waitForFunction(() => document.body.dataset.shown === "new", null, { timeout: 30_000 });
        await page.getByRole("button", { name: look === "light" ? "Light" : "Dark" }).click();
        const frame = page.locator("#window");
        await frame.evaluate((el, [width, height]) => { document.body.style.display = "block"; Object.assign(el.style, { width: width + "px", height: height + "px" }); }, [width, height]);
        for (const { id } of examples.list.filter(({ id }) => !only || only.includes(id))) {
          await page.evaluate(() => delete document.body.dataset.shown);
          await page.locator("#scene").evaluate((el, id) => { el.value = id; el.dispatchEvent(new Event("change")); }, id);
          await page.waitForFunction(id => document.body.dataset.shown === id, id, { timeout: 30_000 });
          // Pictures and fonts arrive after the text, and a lost line is told about after a moment.
          await page.waitForTimeout(id === "offline" ? 1900 : 250);
          await (await (await frame.elementHandle()).contentFrame()).evaluate(still, home);
          await frame.screenshot({ path: path.join(folder, `${id}-${size}-${look}.png`), animations: "disabled" });
        }
      }
    }
    return examples.list;
  } finally {
    await page.close();
    served.page.httpServer.closeAllConnections?.();
    await Promise.allSettled([examples.close(), served.page.close()]);
  }
}

/**
 * More differing pixels than FEW is a change, so one small sign is enough. A pixel differs when red, green and blue together are more
 * than FAINT apart. Drawing the same thing twice can give 3, and neighbouring greys in app.css are 12 apart.
 */
const FEW = 8, FAINT = 6;

/** How many pixels differ between the pictures in `before` and `after`, for those where it is a change. */
export async function differences(browser, folder, names) {
  const page = await browser.newPage();
  const data = (when, name) => `data:image/png;base64,${readFileSync(path.join(folder, when, name)).toString("base64")}`;
  const found = {};
  for (const name of names) {
    const count = await page.evaluate(async ([sources, faint]) => {
      const [a, b] = await Promise.all(sources.map(async source => {
        const image = await createImageBitmap(await (await fetch(source)).blob());
        const canvas = new OffscreenCanvas(image.width, image.height).getContext("2d");
        canvas.drawImage(image, 0, 0);
        return canvas.getImageData(0, 0, image.width, image.height).data;
      }));
      let changed = 0;
      for (let i = 0; i < a.length; i += 4) if (Math.abs(a[i] - b[i]) + Math.abs(a[i + 1] - b[i + 1]) + Math.abs(a[i + 2] - b[i + 2]) > faint) changed++;
      // Another size is a change of the whole picture.
      return a.length === b.length ? changed : Math.max(a.length, b.length) / 4;
    }, [[data("before", name), data("after", name)], FAINT]);
    if (count > FEW) found[name] = count;
  }
  await page.close();
  return found;
}

function comparison(list, looks, differ, about) {
  const text = words => words.replace(/[&<>"]/g, c => `&#${c.charCodeAt(0)};`);
  const shots = looks.flatMap(look => SIZES.flatMap(([size, width]) => list.map(scene => ({ ...scene, size, width, look, file: `${scene.id}-${size}-${look}.png` }))));
  // The clearest changes first.
  shots.sort((a, b) => (differ[b.file] ?? 0) - (differ[a.file] ?? 0));
  const row = s => `<section class="${differ[s.file] ? "changed" : "same"} ${s.size}"><h2>${text(s.name)} <small>${s.size}${looks.length > 1 ? `, ${s.look}` : ""} · ${differ[s.file] ? `changed, ${differ[s.file]} pixels` : "the same"}</small></h2>
<div><figure><figcaption>Before</figcaption><img loading="lazy" src="before/${s.file}" alt="Before"></figure><figure><figcaption>After</figcaption><img loading="lazy" src="after/${s.file}" alt="After"></figure></div></section>`;
  return `<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>Before and after</title>
<style>:root{color-scheme:dark;font:15px/1.5 system-ui,sans-serif;background:#0d1726;color:#dbe5f3}body{margin:0 auto;max-width:1900px;padding:20px}h2{font-size:17px;margin:32px 0 8px}small{font-weight:400;color:#8ea3c0}
.changed small{color:#ffd48a}section div{display:flex;gap:16px}figure{margin:0;flex:1;min-width:0}.narrow figure{flex:0 1 430px}img{width:100%;border:1px solid #2b3c56}#only:checked~main .same{display:none}
@media(max-width:700px){section div{flex-direction:column}}</style>
<h1>Before and after</h1><p>${text(about)}</p><input type="checkbox" id="only"><label for="only"> Show only what changed</label><main>${shots.map(row).join("\n")}</main></html>`;
}

export default async function check(args) {
  const options = { before: "", all: false };
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--before" && args[i + 1]) options.before = args[++i];
    else if (args[i] === "--all") options.all = true;
    else fail(`Unknown option ${args[i]}. Use --before <commit>, and --all to also run every browser test.`);
  }
  const began = performance.now();
  const before = base(options.before);
  await packages();
  const programs = await build();
  const browser = await chrome();
  const home = path.join(scratch, "check");
  const out = path.join(scratch, "pictures");
  let stopped = false;
  for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
    // Closing the browser fails whatever runs, and each part then stops the servers it started.
    process.on(signal, () => { stopped = true; void browser.close(); });
  }
  const problems = [];
  try {
    await sweep(home);
    rmSync(out, { recursive: true, force: true });
    mkdirSync(path.join(out, "failed"), { recursive: true });
    console.log(`Compared with ${before.slice(0, 10)}.\n`);

    const changed = [...new Set([git("diff", "--name-only", before), git("ls-files", "--others", "--exclude-standard")].join("\n").split("\n").filter(Boolean))];
    const outside = changed.filter(file => !file.startsWith("app/src/"));
    const tests = changed.filter(file => /^app\/src\/.*\.test\.ts$/.test(file));

    const app = path.join(root, "app");
    const run = async (name, command) => {
      const { code, said } = await quiet(command);
      console.log(`${code ? "FAILED" : "ok    "}  ${name}`);
      if (code) { problems.push(name); console.log(said.trimEnd().split("\n").slice(-60).map(line => "        " + line).join("\n")); }
    };
    await Promise.all([run("types and components (npm run check)", "npm run check --prefix app"), run("the window's own tests (npm test)", "npm test --prefix app")]);

    const older = copyWindow(path.join(home, "older"), before);
    const looks = hasLight(app) || hasLight(older) ? ["dark", "light"] : ["dark"];
    // The window shows where its projects are, so the two paths are equally wide in the pictures.
    const shoot = (when, from, wanted) => photograph({ browser, app: from, home: path.join(home, when === "before" ? "b" : "d"), programs, wanted, folder: path.join(out, when), looks });
    console.log("\nThe built window with a real server and the pretend agent:");
    const window = await shipped({ app, outDir: path.join(home, "dist"), wanted: 15_300 });
    const act = behaviour({ browser, programs, home: path.join(home, "behaviour"), origin: window.origin, pictures: path.join(out, "failed"), say: line => stopped || console.log(line) });
    const [acted, ...pictures] = await Promise.allSettled([act, shoot("before", older, 15_400), shoot("after", app, 15_500)]);
    await window.page.close();
    if (stopped) return;
    if (acted.status === "rejected") throw acted.reason;
    problems.push(...acted.value);
    const wrong = pictures.find(p => p.status === "rejected");
    if (wrong) {
      problems.push("pictures");
      console.log(`\nFAILED  pictures before and after\n        ${wrong.reason.message}`);
    } else {
      const list = pictures[1].value;
      const names = looks.flatMap(look => SIZES.flatMap(([size]) => list.map(({ id }) => `${id}-${size}-${look}.png`)));
      const differ = await differences(browser, out, names);
      const different = names.filter(n => differ[n]);
      const page = path.join(out, "index.html");
      writeFileSync(page, comparison(list, looks, differ, `Before is ${before.slice(0, 10)}. After is ${git("branch", "--show-current") || git("rev-parse", "--short", "HEAD")} as it is now. The same examples from a real server with the pretend agent.`));
      console.log(`\nok      ${names.length} pairs of pictures, ${different.length} changed. Open ${page}`);
      if (different.length) console.log(`        Changed: ${different.map(n => n.replace(".png", "")).join(", ")}`);
    }

    if (options.all) {
      if (process.platform === "win32") {
        problems.push("every browser test (not run: they need Linux or a Mac)");
      } else {
        console.log("\nEvery browser test, in Chrome:");
        const child = spawn(process.execPath, [path.join(root, "tools/browser-matrix.cjs")], { cwd: root, stdio: "inherit", env: { ...process.env, ENGINE: process.env.ENGINE ?? "chrome" } });
        if (await new Promise(done => child.on("exit", done))) problems.push("browser tests");
      }
    }
    if (outside.length) console.log(`\nLOOK    Changed outside app/src, which a change to the window should not need. Ask the coordinator:\n        ${outside.slice(0, 12).concat(outside.length > 12 ? `and ${outside.length - 12} more` : []).join("\n        ")}`);
    if (tests.length) console.log(`\nLOOK    Tests were changed. Read that none of them checks less than before:\n        ${tests.join("\n        ")}`);
  } catch (error) {
    if (!stopped) throw error;
  } finally {
    await browser.close().catch(() => {});
    await sweep(home);
    if (stopped) { console.log("\nStopped."); process.exit(130); }
  }
  const time = `${Math.round((performance.now() - began) / 1000)} s`;
  if (problems.length) {
    console.log(`\nNOT READY, after ${time}. Failed: ${problems.join(", ")}`);
    process.exit(1);
  }
  console.log(`\nEverything passed in ${time}.${options.all ? "" : " Before it is brought together with other changes, run it once more with --all."}`);
  process.exit(0);
}
