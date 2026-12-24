// Exercise the built window with isolated browser routes and no network listener.
const assert = require("node:assert/strict");
const path = require("node:path");
const { chromium, firefox, webkit } = require("playwright-core");

async function checkList(browser) {
  const page = await browser.newPage({ viewport: { width: 1000, height: 560 } });
  page.setDefaultTimeout(5000);
  const base = { cwd: "/tmp/example", state: "idle", created: 1, updated: 1 };
  const threads = [
    { ...base, id: "answer", title: "Läs rapporten", unread: true },
    { ...base, id: "question", title: "Choose folder", question: "Vilken mapp?" },
    ...Array.from({ length: 14 }, (_, i) => ({ ...base, id: "job" + i, title: "Jobb " + i, state: "working" })),
  ];
  let socket;
  await page.routeWebSocket("**/ws", ws => {
    socket = ws;
    ws.onMessage(() => ws.send(JSON.stringify({ t: "hello" })));
  });
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.pathname === "/api/state") return route.fulfill({ json: { threads, folders: [], claude: true } });
    if (url.pathname.startsWith("/api/threads/")) {
      return route.fulfill({ json: { rev: 1, items: [{ id: 1, kind: "text", text: "Rapporten är klar.", done: true, ts: 1 }] } });
    }
    if (url.pathname.startsWith("/api/")) return route.fulfill({ json: {} });
    if (url.origin !== "http://127.0.0.1:1430") return route.abort();
    return route.fulfill({ path: path.join("app/dist", url.pathname === "/" ? "index.html" : url.pathname) });
  });
  await page.goto("http://127.0.0.1:1430/#port=1430&token=fixture");
  const waiting = page.locator("nav h2.you i");
  const selected = page.locator("nav button.thread[aria-current=true]");
  assert.equal(await waiting.innerText(), "2");
  const seen = page.waitForRequest(r => r.method() === "PATCH" && r.url().endsWith("/answer") && r.postDataJSON().seen);
  await page.locator("nav").getByText("Läs rapporten", { exact: true }).click();
  await seen;
  await page.waitForFunction(() => document.title === "(1) Styr");
  assert.equal(await waiting.innerText(), "1", "read answer is no longer waiting");
  assert.equal(await page.locator("nav h2:has-text('Recent replies') + button[aria-current=true]").count(), 1);
  assert.equal(await page.locator("nav .scroll").evaluate(el => el.scrollTop), 0, "a read receipt must not scroll the list");
  assert.equal(await selected.locator(".title").innerText(), "Läs rapporten");
  await page.keyboard.press("Control+j");
  await page.locator("main h1").getByText("Choose folder").waitFor();
  assert.equal(await waiting.innerText(), "1", "a question still needs an answer");

  await page.locator("nav").getByText("Jobb 0", { exact: true }).click();
  await page.locator("main .stop").waitFor();
  await page.getByText("Rapporten är klar.", { exact: true }).waitFor();
  socket.send(JSON.stringify({ t: "thread", thread: "job0", rev: 2, data: { ...threads[2], state: "idle" } }));
  await page.locator("main .stop").waitFor({ state: "hidden" });
  assert.equal(await waiting.innerText(), "1", "finishing in the open window must not add a task");
  assert.equal(await selected.locator(".title").innerText(), "Jobb 0");
}

(async () => {
  for (const [name, engine] of Object.entries({ firefox, chrome: chromium, webkit })) {
    if (process.argv[2] === "chrome" && name !== "chrome") continue;
    const browser = await engine.launch(name === "chrome" ? { channel: "chrome" } : {});
    try {
      await checkList(browser);
      console.log(name, "read answer, steady scroll, next question and live completion passed");
    } finally {
      await browser.close();
    }
  }
})();
