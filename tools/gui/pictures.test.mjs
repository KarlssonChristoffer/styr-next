// The pictures from `check` name every example that looks different, also when only a grey or a small sign does, and no other.
// Needs a browser, Playwright on NODE_PATH and Rust: node --test tools/gui/pictures.test.mjs
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test, { after, before } from "node:test";
import { chrome } from "./browser.mjs";
import { differences, photograph, still } from "./check.mjs";
import { build, packages } from "./servers.mjs";
import { copyWindow } from "./window.mjs";

const home = mkdtempSync(path.join(tmpdir(), "styr gui Å-"));
const only = ["new", "first", "thinking", "command", "permission-long", "done"];
const names = only.flatMap(id => ["wide", "narrow"].map(size => `${id}-${size}-dark.png`));
let browser, programs;

before(async () => {
  await packages();
  programs = await build();
  browser = await chrome();
});
after(async () => {
  await browser?.close();
  rmSync(home, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
});

/** The window as it is now, with the style of one part changed, beside the window as it is now. */
async function compare(name, file, change) {
  const folder = path.join(home, name);
  // The names of the folders are not equally long, since the window shows where its projects are.
  const sides = [["before", "b", 15_200], ["after", "changed", 15_250]].map(([when, short, wanted]) => {
    const app = copyWindow(path.join(folder, `${when}-window`));
    if (when === "after" && file) {
      const source = readFileSync(path.join(app, file), "utf8");
      writeFileSync(path.join(app, file), source.replace("</style>", `${change}\n</style>`));
    }
    return photograph({ browser, app, home: path.join(folder, short), programs, wanted, folder: path.join(folder, when), looks: ["dark"], only });
  });
  await Promise.all(sides);
  return differences(browser, folder, names);
}

test("a window that has not changed has no changed pictures", async () => {
  assert.deepEqual(await compare("same", ""), {});
});

test("a button that is hard to see in the wide window only is a change there", async () => {
  const found = await compare("deny", "src/parts/Ask.svelte", "  @media (min-width: 800px) { footer .btn.deny { opacity: .25; } }");
  assert.deepEqual(Object.keys(found), ["permission-long-wide-dark.png"]);
});

test("a neighbouring grey is a change", async () => {
  // --side beside --bg, the two closest large surfaces.
  const found = await compare("grey", "src/parts/Ask.svelte", "  .ask { background: var(--bg) !important; }");
  assert.deepEqual(Object.keys(found).sort(), ["permission-long-narrow-dark.png", "permission-long-wide-dark.png"]);
});

test("time that passes looks the same, and another way to write it does not", async () => {
  const page = await browser.newPage();
  const shown = async words => {
    await page.setContent(words.map(word => `<p>${word}</p>`).join(""));
    await page.evaluate(still, "/tmp/x");
    return page.locator("p").allTextContents();
  };
  assert.deepEqual(await shown(["3 s", " after 1 min 0 s", "now", "1 min", "2 min ago", "/tmp/x/web-shop"]), ["0 s", " after 0 s", "now", "now", "now", "/examples/web-shop"]);
  assert.deepEqual(await shown(["3 sec", "1m", "48 tests"]), ["3 sec", "1m", "48 tests"]);
  await page.close();
});

test("a small sign that has another colour is a change in every picture that shows it", async () => {
  const found = await compare("send", "src/parts/Composer.svelte", "  .send { opacity: .6 !important; }");
  assert.deepEqual(Object.keys(found).sort(), [...names].sort());
});
