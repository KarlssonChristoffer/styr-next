// The examples to look at. Each is a real thread on a real server: the pretend agent plays the steps, and the server and the
// window treat them like any other agent's. The steps look like the items in tools/preview/demo.js, and its samples are used here.
import { randomUUID } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";
import { deflateSync } from "node:zlib";
import { project, server, trouble } from "./servers.mjs";

/** The sample conversations of tools/preview, by thread. Only its data is read. The page around it is not run. */
export function samples() {
  const source = readFileSync(fileURLToPath(new URL("../preview/demo.js", import.meta.url)), "utf8").replaceAll("\r\n", "\n");
  const from = source.indexOf("const now ="), to = source.indexOf("const revisions=");
  if (from < 0 || to < from) throw Error("tools/preview/demo.js no longer has its sample conversations where tools/gui/scenes.mjs reads them");
  const { talks } = JSON.parse(runInNewContext(`(() => {${source.slice(from, to)}return JSON.stringify({talks})})()`, { crypto: { randomUUID } }));
  return talks;
}

/** A picture with something in it, so its size and edges can be judged. */
export function picture(width, height, [r, g, b]) {
  const rows = Buffer.alloc((width * 3 + 1) * height);
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const at = y * (width * 3 + 1) + 1 + x * 3;
      // A page with a bar on top, some lines and a button.
      const bar = y < height / 8, line = x > width / 10 && x < width * 0.7 && y > height / 4 && y < height * 0.7 && y % 24 < 8;
      const button = x > width / 10 && x < width / 3 && y > height * 0.78 && y < height * 0.9;
      const shade = bar || button ? [r, g, b] : line ? [190, 194, 200] : [246, 246, 244];
      rows.set(shade, at);
    }
  }
  const table = Array.from({ length: 256 }, (_, n) => { for (let k = 0; k < 8; k++) n = n & 1 ? 0xedb88320 ^ (n >>> 1) : n >>> 1; return n >>> 0; });
  const chunk = (name, data) => {
    const body = Buffer.concat([Buffer.from(name), data]);
    let crc = 0xffffffff;
    for (const byte of body) crc = table[(crc ^ byte) & 255] ^ (crc >>> 8);
    const size = Buffer.alloc(4), sum = Buffer.alloc(4);
    size.writeUInt32BE(data.length);
    sum.writeUInt32BE((crc ^ 0xffffffff) >>> 0);
    return Buffer.concat([size, body, sum]);
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head), chunk("IDAT", deflateSync(rows)), chunk("IEND", Buffer.alloc(0))]).toString("base64");
}
const png = data => ({ media: "image/png", data });

const text = (words, more) => ({ kind: "text", text: words, ...more });
const tool = (name, input, output = "", more) => ({ kind: "tool", name, input, output, ...more });
const bash = (command, description, output, more) => tool("Bash", { command, description }, output, more);
const thinking = { kind: "thinking" };
const hold = { kind: "hold" };
const allow = rule => [{ type: "addRules", behavior: "allow", rules: [{ toolName: "Bash", ruleContent: rule }], destination: "localSettings" }];

const LONG_COMMAND = `docker compose --project-name shop-checkout --file deploy/compose.yml --file deploy/compose.staging.yml run --rm --env NODE_ENV=production --env LOG_LEVEL=debug web sh -c '
  set -eu
  npm ci --no-audit --no-fund
  npm run build -- --mode staging --base /checkout/
  node scripts/check-links.mjs --root dist --ignore "https://example.com/*" --timeout 30000
  node scripts/compare-sizes.mjs --before reports/before.json --after dist/report.json --limit 250kB
  tar --create --gzip --file artifacts/checkout-staging.tar.gz dist
'`;

const ANSWER = `The checkout button now says **Pay** instead of *Continue*. It was in two places:

- \`src/checkout/Button.svelte\`, which the page shows
- \`src/checkout/receipt.ts\`, where the words are used again in the email

## What I checked

1. All 48 tests pass.
2. The button fits on one line down to 320 pixels.
3. Screen readers say the amount too.

| Language | Before | After |
|---|---|---|
| English | Continue | Pay |
| Swedish | Fortsätt | Betala |
| German | Weiter | Jetzt bezahlen |

\`\`\`ts
export const label = (language: string) => (language === "sv" ? "Betala" : "Pay");
\`\`\`

> The German text is longer than the others. I left the button's width alone.

Read more in [the design notes](https://example.com/notes). Should I change the order history too?`;

/** What the agent does, by the exact words that start it. "*" is for whatever else is written. */
function plays() {
  const { chat, work, review, history } = samples();
  const said = talk => talk.find(item => item.kind === "user").text;
  const read = tool("Read", { file_path: "src/checkout.ts" }, "1\texport const label = \"Continue\";");
  return {
    names: { done: said(chat), thinking: said(work), permission: said(review), history: said(history) },
    steps: {
      [said(chat)]: chat,
      [said(work)]: [...work, thinking, hold],
      [said(review)]: review.map(item => item.kind === "ask"
        ? { ...item, yes: [text("Last night’s backup finished at 02:14 without errors.")], no: [text("I left the report alone. Tell me if you want to check it another way.")] } : item),
      [said(history)]: history,
      "Add a phone number to the order form.": [hold],
      "Explain how the discount codes work.": [thinking, text("Discount codes are checked in two steps. First the shop looks at the **form** of the code, then at whether it still applies:\n\n1. `parseCode` removes spaces and makes the letters large\n2. `findCampaign` reads the campaign and its end date\n\nThe second step also runs again when the order is paid, because a campaign can end while", { done: false })],
      "Rename the checkout button to Pay.": [
        thinking, text("I’ll look at the code first."), read, tool("Grep", { pattern: "Continue", path: "src" }, "src/checkout.ts\nsrc/receipt.ts"),
        tool("Edit", { file_path: "src/checkout.ts", old_string: "export const label = \"Continue\";\nexport const wide = false;", new_string: "export const label = \"Pay\";\nexport const wide = false;\nexport const spoken = \"Pay the order\";" }, "ok"),
        bash("npm test", "Run the tests", "2 of 48 tests failed\n  receipt shows the button's words\n  email uses the same words", { status: "failed" }),
        text("Two tests expect the old words. I’ll update the receipt as well."),
        tool("Write", { file_path: "src/receipt.ts", content: "import { label } from \"./checkout\";\n\nexport const line = `${label} now`;\n" }, "ok"),
        bash("npm test", "Run the tests", "48 tests passed"), text(ANSWER),
      ],
      "Build the staging version.": [thinking, text("I’ll build it the same way as the release."), bash(LONG_COMMAND, "Build and check the staging version", "", { status: "running" })],
      "Go through the checkout one step at a time.": [
        ...["Read the code", "Rename the button", "Run the tests"].map((subject, i) => tool("TaskCreate", { subject }, `Task #${i + 1} created successfully: ${subject}`)),
        tool("TaskUpdate", { taskId: "1", status: "completed" }, "ok"), tool("TaskUpdate", { taskId: "2", status: "in_progress" }, "ok"), read, thinking, hold,
      ],
      "Choose a colour for the button.": [
        text("Both colours have enough contrast."),
        { kind: "ask", what: "question", input: { questions: [{ question: "Which colour should the button have?", header: "Colour", multiSelect: false, options: [{ label: "Blue", description: "The same as the links" }, { label: "Green", description: "Calmer, and used for finished orders" }, { label: "Black", description: "Stands out the most on a white page" }] }] }, yes: [text("I’ll use that colour.")], no: [text("I’ll wait with the colour.")] },
      ],
      "Prepare the launch.": [
        { kind: "ask", what: "question", input: { questions: [
          { question: "Which markets should get it first?", header: "Markets", multiSelect: true, options: [{ label: "Sweden", description: "Most customers" }, { label: "Germany", description: "Needs a longer button text" }, { label: "Finland", description: "Has its own payment page" }, { label: "Norway", description: "Another currency" }] },
          { question: "When should it be published?", header: "Time", multiSelect: false, options: [{ label: "Tonight", description: "After 22:00, when few people shop" }, { label: "Monday morning", description: "Everyone is here if something breaks" }] },
          { question: "Should customers be told?", header: "News", multiSelect: false, options: [{ label: "Yes, by email" }, { label: "Yes, on the page" }, { label: "No" }] },
        ] }, yes: [text("Then I know what to prepare.")], no: [text("I’ll wait with the launch.")] },
      ],
      "Publish the checkout to staging.": [
        text("The build is ready. This would upload it."),
        { kind: "ask", what: "permission", tool: "Bash", input: { command: LONG_COMMAND, description: "Build, check and pack the staging version" }, rules: allow("docker compose:*"), yes: [text("The staging version is up.")], no: [text("I left staging as it was.")] },
      ],
      "Plan the move to the new payment page.": [
        thinking, { kind: "ask", what: "plan", input: { plan: "# Move to the new payment page\n\nThe old page stays until the last step, so every step can be undone.\n\n1. **Add the new page** behind a setting that is off\n2. Move the form and keep the names of its fields\n3. Send one order in a hundred to the new page\n4. Compare errors for a week\n5. Remove the old page and `src/checkout/legacy.ts`\n\n## Not included\n\n- New payment methods\n- Changes to the receipt\n\n```sh\nnpm run build -- --flag new-payment\n```" }, yes: [text("I’ll start with the first step.")], no: [text("I’ll change the plan.")] },
      ],
      "Update the packages.": [text("I’ll see which are old."), bash("npm outdated", "List old packages", "", { status: "failed" }), { kind: "turn", error: "API Error: 529 {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}" }],
      "Measure the start page.": [bash("npm run measure", "Measure the start page", "", { status: "running" })],
      "Also measure it on a slow connection.": [text("I’ll measure that too.")],
      "Write the result in the report as a table.": [text("The table is in the report.")],
      "Clean up the old images.": [text("I’ll list the ones nobody uses."), { kind: "exit", queued: true, error: "The agent lost its connection" }],
      "Make the start page look like this picture.": [
        text("I’ll compare it with the page as it is now."), tool("Read", { file_path: "reports/start-page.png" }, "", { images: [picture(960, 600, [60, 130, 90])] }), text("The bar is green today and should be blue. The rest is the same."),
      ],
      "Check every link on the site.": [bash("npm run links", "Check every link", "", { status: "running" })],
      "Tidy up the names in the settings file.": [text("The names follow the same pattern now.")],
      "Old question about opening hours.": [text("The opening hours are in `settings/shop.json`. You can close this one.")],
      "*": [
        { ...thinking, ms: 1200 }, text("I’ll look at the code first.", { ms: 25 }), { ...read, ms: 900 }, bash("npm test", "Run the tests", "48 tests passed", { ms: 1500 }),
        text("This is the pretend agent, so nothing was changed. A real one would now tell you **what it did**, which files it changed and how it checked them.\n\n- `src/checkout.ts`\n- `src/receipt.ts`\n\nShould I go on with the next step?", { ms: 25 }),
      ],
    },
  };
}

/**
 * What can be looked at, in the order of the menu. `text` is the message that starts it, `then` what happens after that, and
 * `until` how the thread looks when it is ready. `server` is another one than the main one.
 */
export function scenes() {
  const { names, steps } = plays();
  const more = words => ({ send: words });
  const list = [
    // `list` is about the thread list, so a narrow window shows that and not the chat.
    { id: "empty", name: "Nothing yet", server: "empty" },
    { id: "new", name: "New thread" },
    { id: "first", name: "First message sent", text: "Add a phone number to the order form.", until: "working" },
    { id: "thinking", name: "Thinking", text: names.thinking, until: "thinking" },
    { id: "writing", name: "Writing a reply", text: "Explain how the discount codes work.", until: "writing" },
    { id: "steps", name: "Working through a list", text: "Go through the checkout one step at a time.", until: "thinking" },
    { id: "command", name: "A long command runs", text: "Build the staging version.", until: "tool" },
    { id: "tools", name: "Finished, with tools and a long reply", text: "Rename the checkout button to Pay.", until: "idle" },
    { id: "done", name: "Finished, short", text: names.done, until: "idle" },
    { id: "question", name: "One question", text: "Choose a colour for the button.", until: "needs_you" },
    { id: "questions", name: "Several questions", text: "Prepare the launch.", until: "needs_you" },
    { id: "permission", name: "Permission, short command", text: names.permission, until: "needs_you" },
    { id: "permission-long", name: "Permission, long command", text: "Publish the checkout to staging.", until: "needs_you" },
    { id: "plan", name: "A plan to approve", text: "Plan the move to the new payment page.", until: "needs_you" },
    { id: "error", name: "Stopped by an error", text: "Update the packages.", until: "failed" },
    { id: "stopped", name: "Stopped by you", text: "Check every link on the site.", until: "tool", then: [{ stop: true }] },
    { id: "queued", name: "Messages waiting for the agent", text: "Measure the start page.", until: "tool", then: [more("Also measure it on a slow connection."), more("Write the result in the report as a table.")] },
    { id: "failed", name: "A message the agent never read", text: "Clean up the old images.", until: "writing", then: [more("Keep the ones from this year."), { until: "failed" }] },
    { id: "unsent", name: "A message that was not sent", text: names.history, until: "idle", unsent: "And how long do 100,000 entries take?" },
    { id: "offline", name: "No connection", server: "offline", text: names.done, until: "idle" },
    { id: "pictures", name: "Pictures", text: "Make the start page look like this picture.", until: "idle", images: [png(picture(960, 600, [40, 90, 200])), png(picture(300, 640, [200, 90, 60]))] },
    { id: "names", name: "Long names", text: "Tidy up the names in the settings file.", until: "idle", folder: "customer-portal-with-an-unusually-long-project-name-that-never-seems-to-end", then: [{ title: "Tidy up every name in the settings file so that the shop, the customer portal and the warehouse all call the same thing by the same name, incl. Donaudampfschifffahrtsgesellschaftskapitänsmütze" }] },
    { id: "many", name: "Many threads", server: "many", list: true },
    { id: "archived", name: "Archived", text: "Old question about opening hours.", until: "idle", then: [{ archive: true }] },
  ];
  for (const scene of list) if (scene.text && !steps[scene.text]) throw Error(`The example "${scene.id}" has no steps`);
  return { list, steps };
}

const VERBS = ["Fix", "Rename", "Test", "Move", "Describe", "Speed up", "Remove", "Check"];
const THINGS = ["the order form", "the login page", "old invoices", "the search", "the weekly report", "image sizes", "the settings"];

/** The servers with the examples in them. `origin` is the page they are looked at from. */
export function gallery({ programs, home, origin }) {
  const { list, steps } = scenes();
  const file = path.join(home, "scenes.json");
  writeFileSync(file, JSON.stringify(steps));
  // Nobody watches these being written, so their agents are done at once.
  const quick = path.join(home, "scenes-quick.json");
  writeFileSync(quick, JSON.stringify({ ...steps, "*": [text("That is done, and the tests pass.")] }));
  const make = name => server({ programs, home: path.join(home, name), origin, ...(name === "many" ? { scenes: quick, env: { FAKE_PACE: "0" } } : { scenes: file }) });
  const servers = { main: make("main"), empty: make("empty"), many: make("many"), offline: make("offline") };
  const ids = {};
  const ready = {};

  async function until(on, id, state) {
    for (const end = Date.now() + 10_000; Date.now() < end;) {
      const { threads } = await on.api("GET", "state");
      const thread = threads.find(t => t.id === id);
      if (thread.state === state || (thread.state === "working" && thread.activity?.phase === state)) return thread;
      await sleep(5);
    }
    throw trouble(`An example never became "${state}".`);
  }
  const send = (on, id, text) => on.api("POST", `threads/${id}/send`, { uuid: randomUUID(), text, images: [] });

  async function thread(on, { text, folder = "web-shop", images = [] }) {
    const cwd = project(on.home, folder);
    await on.api("POST", "trust", { cwd });
    return (await on.api("POST", "threads", { cwd, text, images, uuid: randomUUID() })).id;
  }

  async function prepare(scene) {
    const on = servers[scene.server ?? "main"];
    if (!scene.text) return;
    const id = await thread(on, scene);
    ids[scene.id] = id;
    if (scene.until) await until(on, id, scene.until);
    for (const step of scene.then ?? []) {
      if (step.send) await send(on, id, step.send);
      if (step.stop) { await on.api("POST", `threads/${id}/stop`, {}); await until(on, id, "idle"); }
      if (step.until) await until(on, id, step.until);
      if (step.title) await on.api("PATCH", `threads/${id}`, { title: step.title });
      if (step.archive) await on.api("PATCH", `threads/${id}`, { archived: true });
    }
    // Only some answers are new. In a real list most have been read.
    if (["done", "unsent", "names", "stopped"].includes(scene.id)) await on.api("PATCH", `threads/${id}`, { seen: true });
  }

  async function fill(on) {
    const folders = ["web-shop", "customer-portal", "warehouse", "invoices"];
    // One is finished before the next begins, so the list has the same order every time.
    for (let n = 0; n < 48; n++) {
      const kept = n % 12 === 5 ? "Prepare the launch." : n % 12 === 7 ? "Build the staging version." : "";
      const id = await thread(on, { text: kept || `${VERBS[n % 8]} ${THINGS[n % 7]}.`, folder: folders[n % 4] });
      await until(on, id, kept.startsWith("Prepare") ? "needs_you" : kept ? "tool" : "idle");
      // The last ones are archived, and a few of the others have not been read.
      if (!kept && (n > 40 || n % 9)) await on.api("PATCH", `threads/${id}`, n > 40 ? { archived: true } : { seen: true });
    }
  }

  /** A failed start can be tried again from the menu. */
  const once = (name, work) => (ready[name] ??= work().catch(error => { delete ready[name]; throw error; }));
  return {
    list, servers, ids,
    /** Starts what the menu's first choices need. The others are made when they are asked for. */
    async open() {
      await once("main", async () => {
        await servers.main.start();
        // One after another keeps the order of the list the same every time.
        for (const scene of list.filter(s => !s.server && s.text).reverse()) await prepare(scene);
      });
    },
    /** Makes sure an example is there, and says where. */
    async go(id) {
      const scene = list.find(s => s.id === id);
      if (!scene) throw trouble(`There is no example called "${id}".`);
      const name = scene.server ?? "main";
      const on = servers[name];
      await once(name, async () => {
        await on.start();
        if (name === "many") await fill(on);
        else await prepare(scene);
      });
      // Again after it was stopped on purpose.
      if (name !== "main") await on.start();
      return { scene: id, server: name, port: on.port, token: on.token, open: ids[id] ?? null, unsent: scene.unsent ?? null, list: !!scene.list, offline: name === "offline" };
    },
    /** The connection breaks for real. */
    unplug: () => servers.offline.stop(),
    close: () => Promise.all(Object.values(servers).map(s => s.stop())),
  };
}
