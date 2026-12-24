// Moving to the new Styr and back, as its window sees it: node --test tests/upgrade-window.test.mjs
// The built windows of earlier versions and this one take turns with the same browser storage, and are left open while the
// server changes under them. Needs what upgrade-data.test.mjs needs, and Playwright. Known faults are in upgrade-faults.test.mjs.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { after, before, describe, test } from "node:test";
import { build, closeBrowser, LARGE, NEW, OLD, profile, scratch, sleep, SMALL, start, talk, until } from "./upgrade-kit.mjs";

before(() => Promise.all([NEW, ...Object.keys(OLD)].map(build)));
after(closeBrowser);

const LATER = "later 0.3.0";

/** A server with these threads at rest in a trusted folder. */
async function begun(t, version, titles) {
  const place = scratch(t);
  const server = await start(t, version, place);
  await server.ask("POST", "trust", { cwd: place.project });
  const me = talk(server, place.project), ids = {};
  for (const title of titles) ids[title] = await me.whole(title + " heter tråden");
  return { place, server, me, ids };
}

test("the new window opens every draft, picture and unsent message the later 0.3.0 left", async t => {
  const { place, server, ids } = await begun(t, LATER, ["Alfa", "Beta", "Gamma", "Delta"]);
  const user = await profile(t);
  let window = await user.open(LATER, server, place.project);
  await window.go("Alfa");
  await window.box.fill("Utkast åäö 🐾\nmed två rader");
  await window.go("Beta");
  await window.box.fill("Utkast med bild");
  await window.attach(SMALL, "image/gif");
  await until("the picture is attached", window.attached);
  // One message never reaches the server. Another does, but its window never hears so.
  await window.page.route("**/api/threads/*/send", route => route.request().url().includes(ids.Gamma) ? route.abort() : route.fetch().then(() => {}));
  await window.go("Gamma");
  await window.attach(SMALL, "image/gif");
  await window.box.fill("Aldrig framme");
  await window.box.press("Enter");
  await window.go("Delta");
  await window.box.fill("Framme utan kvitto");
  await window.box.press("Enter");
  await until("it arrives", async () => (await server.items(ids.Delta)).some(i => i.text === "Framme utan kvitto" && i.status === "read"));
  // A first message without an answer, and the next one begun.
  await window.page.route("**/api/threads", route => route.abort());
  await window.fresh();
  await window.box.fill("Första meddelandet");
  await window.box.press("Enter");
  await sleep(300);
  await window.close();
  await sleep(300);
  assert.ok(!(await server.items(ids.Gamma)).some(i => i.text === "Aldrig framme"), "it did arrive");
  assert.equal((await server.call("GET", "state")).threads.length, 4, "the first message did arrive");
  await server.quit();

  const next = await start(t, NEW, place);
  window = await user.open(NEW, next, place.project);
  assert.equal(await window.page.locator("main .composer textarea").count(), 1);
  assert.equal((await window.find("Alfa")).box, "Utkast åäö 🐾\nmed två rader");
  const beta = await window.find("Beta");
  assert.deepEqual([beta.box, beta.pictures], ["Utkast med bild", 1]);
  assert.match((await window.find("Gamma")).thread, /Aldrig framme/);
  await window.go("Delta");
  await sleep(500);
  assert.equal((await next.items(ids.Delta)).filter(i => i.text === "Framme utan kvitto").length, 1, "it was sent twice");
  assert.ok(!(await window.stored()).includes("Framme utan kvitto"), "a delivered message still waits");
  await window.fresh();
  assert.equal(await window.box.inputValue(), "Första meddelandet");
});

describe("what the new window cannot place by itself", { concurrency: 3 }, () => {
  const panel = window => window.page.locator("main .recovery");
  for (const old of ["0.2.0", "first 0.3.0"]) {
    test(`a first message from ${old} is shown under New thread, and the user chooses`, async t => {
      const { place, server } = await begun(t, old, ["Alfa"]);
      const user = await profile(t);
      let window = await user.open(old, server, place.project);
      await window.page.route("**/api/threads", route => route.request().method() === "POST" ? new Promise(() => {}) : route.continue());
      await window.fresh();
      await window.box.fill("Första meddelandet");
      await window.box.press("Enter");
      await sleep(300);
      // The server first: the browser can let a held request through as its page closes.
      await server.quit();
      await window.close();

      const next = await start(t, NEW, place);
      assert.equal((await next.call("GET", "state")).threads.length, 1);
      window = await user.open(NEW, next, place.project);
      await window.page.getByText("Styr found unsent text from earlier.").waitFor();
      await window.fresh();
      assert.equal(await window.box.inputValue(), "");
      assert.match(await panel(window).innerText(), /Message from earlier[^]*may have been sent[^]*Första meddelandet/);
      // Not choosing changes nothing.
      await window.close();
      window = await user.open(NEW, next, place.project);
      await window.fresh();
      await window.box.fill("Nytt");
      await panel(window).getByRole("button", { name: "Add to message" }).click();
      await until("it is in the box", async () => await window.box.inputValue() === "Första meddelandet\nNytt");
      await sleep(300);
      await window.close();
      window = await user.open(NEW, next, place.project);
      await window.fresh();
      assert.deepEqual([await window.box.inputValue(), await panel(window).count()], ["Första meddelandet\nNytt", 0]);
      assert.equal((await next.call("GET", "state")).threads.map(x => x.title).join(), "Alfa heter tråden", "it was sent by itself");
    });
  }

  test("an old draft does not touch a newer one in the same thread", async t => {
    const { place, server } = await begun(t, "0.2.0", ["Alfa"]);
    const user = await profile(t);
    const write = async (version, server, text) => {
      const window = await user.open(version, server, place.project);
      await window.go("Alfa");
      await window.box.fill(text);
      await sleep(400);
      return window;
    };
    await server.quit();
    let next = await start(t, NEW, place);
    await (await write(NEW, next, "Nyare utkast")).close();
    await next.quit();
    const older = await start(t, "0.2.0", place);
    await (await write("0.2.0", older, "Äldre utkast")).close();
    await older.quit();
    next = await start(t, NEW, place);
    const window = await user.open(NEW, next, place.project);
    await window.go("Alfa");
    assert.equal(await window.box.inputValue(), "Nyare utkast");
    assert.match(await panel(window).innerText(), /Äldre utkast/);
    await panel(window).getByRole("button", { name: "Delete" }).click();
    await panel(window).waitFor({ state: "detached" });
    assert.equal(await window.box.inputValue(), "Nyare utkast");
    assert.ok(!(await window.stored()).includes("Äldre utkast"));
  });

  test("large pictures under a lost key come back with their draft and their unsent message", async t => {
    const { place, server } = await begun(t, NEW, ["Alfa", "Beta"]);
    const user = await profile(t);
    let window = await user.open(NEW, server, place.project);
    await window.page.route("**/api/threads/*/send", route => route.abort());
    for (const title of ["Alfa", "Beta"]) {
      await window.go(title);
      await window.box.fill("Bild i " + title);
      await window.attach(LARGE, "image/png");
      await until("the picture is attached", window.attached);
      await until("the draft is saved", async () => (await window.stored()).includes("Bild i " + title));
      await sleep(500);
    }
    await window.box.press("Enter");
    await sleep(500);
    await window.close();
    await server.quit();
    fs.writeFileSync(path.join(place.home, "token"), "");

    const next = await start(t, NEW, place);
    window = await user.open(NEW, next, place.project);
    await window.page.getByText("Styr had lost its key and made a new one.").waitFor();
    await sleep(500);
    // Also when it is opened once more, from its new place.
    for (let n = 0; n < 2; n++) {
      const { box, pictures } = await window.find("Alfa");
      assert.deepEqual([box, pictures], ["Bild i Alfa", 1]);
      const beta = await window.find("Beta");
      assert.deepEqual([beta.box, beta.pictures], ["", 0]);
      assert.match(beta.thread, /Bild i Beta/);
      await window.close();
      window = await user.open(NEW, next, place.project);
    }
    await window.go("Beta");
    await window.page.getByRole("button", { name: "Try again" }).click();
    await until("it arrives whole", async () => (await next.items((await next.call("GET", "state")).threads.find(x => x.title.startsWith("Beta")).id))
      .some(i => i.text === "Bild i Beta" && i.images.length === 1));
  });
});

describe("a visit to an old version", { concurrency: 3 }, () => {
  for (const old of Object.keys(OLD)) {
    test(`leaves the new one's drafts, pictures and unsent messages for the return: ${old}`, async t => {
      const { place, server, ids } = await begun(t, NEW, ["Alfa", "Beta", "Gamma", "Delta"]);
      const user = await profile(t);
      let window = await user.open(NEW, server, place.project);
      await window.go("Alfa");
      await window.box.fill("Utkast alfa");
      for (const [title, bytes, media] of [["Beta", SMALL, "image/gif"], ["Gamma", LARGE, "image/png"]]) {
        await window.go(title);
        await window.box.fill("Utkast " + title);
        await window.attach(bytes, media);
        await until("the picture is attached", window.attached);
        await until("the draft is saved", async () => (await window.stored()).includes("Utkast " + title));
        await sleep(500);
      }
      await window.page.route("**/api/threads/*/send", route => route.abort());
      await window.go("Delta");
      await window.box.fill("Aldrig framme");
      await window.box.press("Enter");
      await sleep(300);
      await window.close();
      await sleep(300);
      assert.ok(!(await server.items(ids.Delta)).some(i => i.text === "Aldrig framme"), "it did arrive");
      await server.quit();

      const older = await start(t, old, place);
      window = await user.open(old, older, place.project);
      for (const title of ["Alfa", "Beta", "Gamma", "Delta"]) await window.go(title);
      await window.close();
      await older.quit();

      const again = await start(t, NEW, place);
      window = await user.open(NEW, again, place.project);
      assert.equal((await window.find("Alfa")).box, "Utkast alfa");
      for (const title of ["Beta", "Gamma"]) {
        const { box, pictures } = await window.find(title);
        assert.deepEqual([box, pictures], ["Utkast " + title, 1]);
      }
      assert.match((await window.find("Delta")).thread, /Aldrig framme/);
    });
  }
});

/** Swaps the server under an open window, on the same port, as when only one of them has been replaced. */
async function swapped(t, shown, serving) {
  const { place, server, ids } = await begun(t, shown, ["Alfa", "Beta"]);
  const user = await profile(t);
  const window = await user.open(shown, server, place.project);
  await window.go("Alfa");
  await window.box.fill("Skrivet före bytet");
  await sleep(300);
  await server.kill();
  const next = await start(t, serving, place, { env: { STYR_PORT: String(server.port) } });
  await window.page.waitForResponse(r => r.url().endsWith("/api/state") && r.ok(), { timeout: 15000 });
  await sleep(300);
  assert.equal(await window.box.inputValue(), "Skrivet före bytet");
  return { place, server: next, me: talk(next, place.project), ids, window };
}
const allow = window => window.page.getByRole("button", { name: /^(Tillåt|Allow once)/ }).first();
const queued = async ({ window, server, me, ids }) => {
  await window.go("Beta");
  await window.box.fill("långsamt");
  await window.box.press("Enter");
  await until("the slow step", async () => (await server.items(ids.Beta)).some(i => i.kind === "tool" && i.status === "running"));
  await window.box.fill("Ta tillbaka mig");
  await window.box.press("Enter");
  await until("it waits", async () => (await me.row(ids.Beta, "Ta tillbaka mig"))?.status === "queued");
  await window.page.getByRole("button", { name: /^(Ta bort|Take back)$/ }).last().click();
};

describe("a window left open while the server changes", { concurrency: 3 }, () => {
  for (const [shown, serving] of [["first 0.3.0", NEW], [LATER, NEW], [NEW, LATER]]) {
    test(`${shown} window, ${serving} server: it sends, answers, takes back and starts threads`, async t => {
      const all = await swapped(t, shown, serving), { window, server, me, ids } = all;
      await window.box.press("Enter");
      await until("it is read", async () => (await me.row(ids.Alfa, "Skrivet före bytet"))?.status === "read");
      await window.box.fill("lov");
      await window.box.press("Enter");
      await me.asked(ids.Alfa);
      await sleep(700);
      await allow(window).click();
      await sleep(200);
      if ((await server.thread(ids.Alfa)).state === "needs_you") await window.page.keyboard.press("Enter");
      await until("the answer counts", async () => (await server.items(ids.Alfa)).some(i => i.kind === "ask" && i.status === "allowed"));
      await queued(all);
      await until("the words are back in the box", async () => await window.box.inputValue() === "Ta tillbaka mig");
      assert.equal(await me.row(ids.Beta, "Ta tillbaka mig"), undefined);
      await window.fresh();
      await window.box.fill("Ny tråd i blandat läge");
      await window.box.press("Enter");
      await until("the thread", async () => (await server.call("GET", "state")).threads.some(x => x.title === "Ny tråd i blandat läge"));
    });
  }

  for (const old of ["0.2.0", "first 0.3.0"]) {
    test(`new window, ${old} server: it says that the server is too old instead of risking an answer or a message`, async t => {
      const all = await swapped(t, NEW, old), { window, server, me, ids } = all;
      await window.box.press("Enter");
      await until("it is read", async () => (await me.row(ids.Alfa, "Skrivet före bytet"))?.status === "read");
      await window.box.fill("lov");
      await window.box.press("Enter");
      const { request } = await me.asked(ids.Alfa);
      await window.page.getByText("Update the Styr server and reopen this window to answer safely.").waitFor();
      assert.equal(await allow(window).count(), 0);
      await server.call("POST", `threads/${ids.Alfa}/answer`, { request, choice: "allow" });
      await queued(all);
      await window.page.getByText("Could not check the message. Reconnect or update the server before taking it back.").waitFor();
      assert.equal((await me.row(ids.Beta, "Ta tillbaka mig")).status, "queued");
    });
  }

  test("0.2.0 window, new server: a folder it never asked about keeps the message and says why", async t => {
    const { window, server, me, ids } = await swapped(t, "0.2.0", NEW);
    await window.box.press("Enter");
    await until("it is kept", async () => (await me.row(ids.Alfa, "Skrivet före bytet"))?.status === "failed");
    await window.page.getByText("Approve the folder in New thread before continuing.").first().waitFor();
    await server.call("POST", "trust", { cwd: (await server.thread(ids.Alfa)).cwd });
    await window.page.getByRole("button", { name: "Skicka nu" }).click();
    await until("it is read", async () => (await me.row(ids.Alfa, "Skrivet före bytet"))?.status === "read");
  });
});
