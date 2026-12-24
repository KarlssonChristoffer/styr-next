// Faults that were found when moving to the new Styr and back. Every test here says what should happen.
//   unshare -Urm node --test tests/upgrade-faults.test.mjs
// Without unshare the two about a full disk are skipped. Needs what upgrade-data, upgrade-disk and upgrade-window need.
// See "Going back to an earlier version" in docs/ARCHITECTURE.md.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { after, before, describe, test } from "node:test";
import { build, closeBrowser, crowded, NEW, OLD, ownMounts, profile, scratch, sleep, start, talk, until } from "./upgrade-kit.mjs";

before(() => Promise.all([NEW, ...Object.keys(OLD)].map(build)));
after(closeBrowser);

const noDisk = !ownMounts() && "run under unshare -Urm for a disk of its own";

/** A server with these threads at rest in a trusted folder. */
async function begun(t, version, titles, options) {
  const place = scratch(t);
  const server = await start(t, version, place, options);
  await server.ask("POST", "trust", { cwd: place.project });
  const me = talk(server, place.project), ids = {};
  for (const title of titles) ids[title] = await me.whole(title + " heter tråden");
  return { place, server, me, ids };
}
const agents = () => fs.readdirSync("/proc").filter(p => /^\d+$/.test(p));

describe("old to new", () => {
  for (const old of ["0.2.0", "first 0.3.0"]) {
    test(`a draft and an unsent message from ${old} can be found in the new window`, async t => {
      const { place, server, ids } = await begun(t, old, ["Alfa", "Beta"]);
      const user = await profile(t);
      let window = await user.open(old, server, place.project);
      await window.go("Alfa");
      await window.box.fill("Mitt utkast");
      await window.page.route("**/api/threads/*/send", route => route.abort());
      await window.go("Beta");
      await window.box.fill("Aldrig framme");
      await window.box.press("Enter");
      await sleep(500);
      const stored = await window.stored();
      assert.ok(stored.includes("Mitt utkast") && stored.includes("Aldrig framme"), "the old window did not keep them");
      await window.close();
      await sleep(300);
      assert.ok(!(await server.items(ids.Beta)).some(i => i.text === "Aldrig framme"), "it did arrive");
      await server.quit();

      window = await user.open(NEW, await start(t, NEW, place), place.project);
      const alfa = await window.find("Alfa"), beta = await window.find("Beta");
      assert.deepEqual({ draft: (alfa.box + alfa.thread).includes("Mitt utkast"), unsent: (beta.box + beta.thread).includes("Aldrig framme") },
        { draft: true, unsent: true });
    });
  }

  test("a lost key is told, since the drafts it named are hidden", async t => {
    const { place, server } = await begun(t, NEW, ["Alfa"]);
    const user = await profile(t);
    let window = await user.open(NEW, server, place.project);
    await window.go("Alfa");
    await window.box.fill("Mitt utkast");
    await sleep(500);
    await window.close();
    await server.quit();
    fs.writeFileSync(path.join(place.home, "token"), "");
    const next = await start(t, NEW, place);
    if (next.refused) return;
    window = await user.open(NEW, next, place.project);
    const { box } = await window.find("Alfa");
    assert.ok(box === "Mitt utkast" || /drafts/i.test(await window.shown()), "the draft is gone and nothing says so");
  });
});

describe("new to old", () => {
  for (const old of Object.keys(OLD)) {
    test(`only a thread whose separate copy was cut off is stopped in ${old}`, { skip: process.platform !== "linux" && "reads /proc" }, async t => {
      const place = scratch(t);
      const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.invalid", ...args], { cwd: place.project }).toString();
      git("init", "-q");
      git("commit", "-q", "--allow-empty", "-m", "start");
      const project = fs.realpathSync(place.project);
      const server = await start(t, NEW, place, { env: { FAKE_COPY: "held" } });
      const me = talk(server, place.project);
      await server.call("POST", "trust", { cwd: place.project });
      const other = await me.whole("Alfa heter tråden");
      const id = await me.begin("i en egen kopia", [], { copy: true });
      await until("the copy is cut off", () => fs.existsSync(path.join(place.project, "stuck")));
      assert.equal((await server.thread(id)).cwd, place.project, "the window is told of the project");
      await server.kill();
      const left = () => [git("worktree", "list", "--porcelain"), fs.readdirSync(place.project).sort(), fs.readdirSync(path.join(place.project, ".claude/worktrees"))];
      const before = left();

      const older = await start(t, old, place);
      const known = new Set(agents());
      const { fake } = await build(old);
      const seen = new Set();
      const look = () => {
        for (const pid of agents().filter(p => !known.has(p))) {
          try { if (fs.readlinkSync(`/proc/${pid}/exe`) === fake) seen.add(fs.readlinkSync(`/proc/${pid}/cwd`)); } catch {}
        }
      };
      // Typing starts an agent ahead of the message.
      await older.ask("POST", `threads/${id}/warm`, {});
      look();
      await older.call("POST", `threads/${id}/send`, { uuid: crypto.randomUUID(), text: "långsamt", images: [] });
      await until("the agent works or the message is refused", async () => {
        look();
        return seen.size || (await older.thread(id)).state === "failed";
      });
      assert.deepEqual([...seen], [], "an agent was started");
      const { status } = await talk(older, place.project).row(id, "långsamt");
      assert.equal(status, "failed", "the message is kept, to send again");
      assert.ok(await talk(older, place.project).row(id, "i en egen kopia"));
      // The rest of that version works, and an agent that is started is seen.
      await talk(older, place.project).say(other, "långsamt");
      await until("the other thread's agent", () => { look(); return seen.has(project); });
      fs.writeFileSync(path.join(project, "go"), "");
      await talk(older, place.project).rest(other);
      fs.rmSync(path.join(project, "go"));
      // It saves the thread in its own way.
      await older.call("PATCH", "threads/" + id, { title: "Nytt namn" });
      await older.quit();
      assert.deepEqual(left(), before);

      const back = await start(t, NEW, place), thread = await back.thread(id);
      assert.deepEqual([thread.title, thread.cwd, thread.copy], ["Nytt namn", place.project, true]);
      const again = await back.ask("POST", `threads/${id}/again`, { uuid: (await talk(back, place.project).row(id, "långsamt")).uuid });
      const why = again.ok ? (await back.thread(id)).error : (await again.json()).error;
      assert.match(why, /Nothing was (sent|started)/);
      assert.equal((await talk(back, place.project).row(id, "långsamt")).status, "failed");
      assert.deepEqual(left(), before);
    });
  }

  for (const old of Object.keys(OLD)) {
    test(`a message nobody knows was read does not look delivered in ${old}`, async t => {
      const { place, server, me, ids } = await begun(t, NEW, ["Alfa"]);
      await me.say(ids.Alfa, "långsamt");
      await until("the slow step", async () => (await server.items(ids.Alfa)).some(i => i.kind === "tool" && i.status === "running"));
      await me.say(ids.Alfa, "Osäkert meddelande");
      await server.kill();
      const between = await start(t, NEW, place);
      const { uuid, status } = await talk(between, place.project).row(ids.Alfa, "Osäkert meddelande");
      assert.equal(status, "uncertain");
      await between.quit();

      const older = await start(t, old, place);
      const answer = await older.ask("POST", `threads/${ids.Alfa}/again`, { uuid });
      assert.equal(answer.status, 200, `it can't be sent again: ${await answer.text()}`);
    });
  }
});

describe("damaged data", () => {
  const damaged = async (t, harm) => {
    const { place, server, ids } = await begun(t, NEW, ["Alfa", "Beta"]);
    await server.quit();
    await harm(place, ids);
    return { place, ids };
  };

  test("one damaged thread leaves the others open", async t => {
    const { place, ids } = await damaged(t, ({ home }, { Alfa }) => {
      const db = new DatabaseSync(path.join(home, "styr.db"));
      db.prepare("UPDATE threads SET data = substr(data, 1, 50) WHERE id = ?").run(Alfa);
      db.close();
    });
    const server = await start(t, NEW, place);
    assert.equal(server.refused, undefined);
    assert.ok((await server.items(ids.Beta)).length);
  });

  test("an emptied database is told, and its log with the last work is left alone", async t => {
    const { place, server } = await begun(t, NEW, ["Alfa"]);
    await server.kill();
    const file = path.join(place.home, "styr.db"), log = file + "-wal", work = fs.readFileSync(log);
    assert.ok(work.length > 10000);
    fs.truncateSync(file, 0);
    const next = await start(t, NEW, place);
    assert.deepEqual({ opened: !next.refused, log: fs.existsSync(log) && fs.readFileSync(log).equals(work) }, { opened: false, log: true });
  });

  test("a damaged database is told by the name of its file", async t => {
    const { place } = await damaged(t, ({ home }) => {
      const file = fs.openSync(path.join(home, "styr.db"), "r+");
      fs.writeSync(file, Buffer.alloc(100, 7), 0, 100, 0);
      fs.closeSync(file);
    });
    assert.match((await start(t, NEW, place)).refused, /styr\.db/);
  });
});

describe("a full disk", () => {
  test("the reason for a refused start reaches the user with no room at all", { skip: noDisk }, async t => {
    const { place: from, server } = await begun(t, "first 0.3.0", ["Alfa"]);
    await server.quit();
    const { place, crowd } = crowded(t, from);
    crowd();
    // The program around the window shows what error.txt holds, and nothing else.
    const { refused, said } = await start(t, NEW, place);
    assert.match(said, /disk/);
    assert.match(refused, /disk/);
  });

  test("an answer that could not be saved is told, not dropped", { skip: noDisk }, async t => {
    const { place: from, server: first, ids } = await begun(t, NEW, ["Alfa"]);
    await first.quit();
    const { place, crowd, room } = crowded(t, from);
    const server = await start(t, NEW, place), me = talk(server, from.project);
    await me.say(ids.Alfa, "långsamt");
    await until("the slow step", async () => (await server.items(ids.Alfa)).some(i => i.kind === "tool" && i.status === "running"));
    crowd();
    fs.writeFileSync(path.join((await server.thread(ids.Alfa)).cwd, "go"), "");
    await me.rest(ids.Alfa);
    room();
    // The next message gives it another chance to save what it held back.
    await me.say(ids.Alfa, "nästa");
    await me.rest(ids.Alfa);
    const items = await server.items(ids.Alfa), { error } = await server.thread(ids.Alfa);
    const answer = items.some(i => i.kind === "text" && i.text === "Du skrev: långsamt");
    assert.ok(answer || error || items.some(i => i.kind === "note"), "the answer is gone and nothing says so");
  });
});

describe("mixed versions", () => {
  test("a start beside a running 0.2.0 leaves that server where its window and --quit find it", async t => {
    const { place, server: older, ids } = await begun(t, "0.2.0", ["Alfa"]);
    // It holds no lock, so only its port is in the way.
    const { refused } = await start(t, NEW, place, { env: { STYR_PORT: String(older.port) } });
    assert.match(refused, /already in use.*earlier version/);
    assert.equal(fs.readFileSync(path.join(place.home, "port"), "utf8"), String(older.port));
    await older.quit();
    const next = await start(t, NEW, place, { env: { STYR_PORT: String(older.port) } });
    assert.ok((await next.items(ids.Alfa)).length);
  });

  test("this version can be told from the 0.3.0 that was installed before", async t => {
    const [now, earlier] = await Promise.all([NEW, "later 0.3.0"].map(async v => {
      const server = await start(t, v, scratch(t));
      return (await fetch(`http://127.0.0.1:${server.port}/health`).then(r => r.json())).styr;
    }));
    assert.ok(now);
    assert.notEqual(now, earlier);
  });

  test("New thread says why it can't start one on a server that is too old", async t => {
    const { place, server } = await begun(t, "0.2.0", ["Alfa"]);
    const window = await (await profile(t)).open(NEW, server, place.project);
    await window.fresh();
    const words = await window.page.locator("main").innerText();
    await window.box.fill("Ny tråd");
    await window.box.press("Enter");
    await sleep(1000);
    const started = (await server.call("GET", "state")).threads.length > 1;
    assert.ok(started || /server/i.test(await window.page.locator("main").innerText()), `nothing happens and it only says: ${words}`);
  });
});
