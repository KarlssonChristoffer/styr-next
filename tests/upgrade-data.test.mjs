// Moving to the new Styr and back, as the server's data sees it: node --test tests/upgrade-data.test.mjs
// Real data from three earlier versions and their own pretend agents. Needs the full history (git fetch --unshallow),
// cached crates and npm ci --prefix app. The first run builds the old versions; STYR_UPGRADE_BUILDS keeps them elsewhere.
// Known faults have tests of their own in upgrade-faults.test.mjs.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { before, describe, test } from "node:test";
import { build, changes, cutOff, fill, NEW, OLD, PICTURES, rows, scratch, shown, sleep, start, talk, TEXT, until } from "./upgrade-kit.mjs";

before(() => Promise.all([NEW, ...Object.keys(OLD)].map(build)));

const clone = (t, from) => {
  const to = scratch(t);
  fs.cpSync(from.home, to.home, { recursive: true });
  return to;
};
const running = async (...given) => {
  const server = await start(...given);
  assert.equal(server.refused, undefined, `${given[1]} did not start: ${server.refused}`);
  return server;
};
const whole = home => assert.equal(rows(home, "PRAGMA integrity_check")[0].integrity_check, "ok");

test("the comparison these tests rest on notices every kind of loss", async t => {
  const place = scratch(t);
  let server = await running(t, NEW, place);
  const ids = await fill(server, place.project, { busy: false, turns: 2 });
  const before = await shown(server);
  await server.quit();
  for (const [what, sql] of Object.entries({
    "a message gone": `DELETE FROM items WHERE id = (SELECT max(id) FROM items WHERE data ->> 'kind' = 'user')`,
    "a changed letter": `UPDATE items SET data = replace(data, 'Åäö', 'Aao')`,
    "a changed picture": `UPDATE images SET bytes = zeroblob(length(bytes)) WHERE id = 1`,
    "a lost picture": `DELETE FROM images WHERE id = 1`,
    "a lost name": `UPDATE threads SET data = json_set(data, '$.title', 'x') WHERE id = '${ids.pictures}'`,
    "a lost archive": `UPDATE threads SET data = json_set(data, '$.archived', json('false'))`,
    "a changed decision": `UPDATE items SET data = json_set(data, '$.status', 'allowed') WHERE data ->> 'status' = 'denied'`,
    "a changed answer": `UPDATE items SET data = json_set(data, '$.answer.message', 'x') WHERE data ->> 'status' = 'denied'`,
    "a thread gone": `DELETE FROM threads WHERE id = '${ids.failed}'`,
    "an extra message": `INSERT INTO items (thread, data) SELECT thread, data FROM items WHERE data ->> 'kind' = 'user' LIMIT 1`,
  })) {
    const damaged = clone(t, place);
    const db = new DatabaseSync(path.join(damaged.home, "styr.db"));
    db.exec(sql);
    db.close();
    server = await running(t, NEW, damaged);
    assert.notDeepEqual(changes(before, await shown(server)), [], what);
    await server.kill();
  }
});

describe("old to new", { concurrency: 4 }, () => {
  for (const old of Object.keys(OLD)) {
    for (const [how, end] of [["closed with questions open", "quit"], ["killed in the middle of work", "kill"]]) {
      test(`${old}, ${how}: every thread, message, picture and decision is still there`, async t => {
        const place = scratch(t);
        let server = await running(t, old, place);
        const ids = await fill(server, place.project);
        const before = await shown(server), trusted = old === "0.2.0" ? [] : rows(place.home, "SELECT * FROM trusted ORDER BY 1");
        await server[end]();
        server = await running(t, NEW, place);
        const after = await shown(server);
        assert.deepEqual(changes(before, after, cutOff(ids)), []);
        // Nobody knows if the agent read these, so the user is asked instead of being told that they were or were not.
        const waiting = after[ids.working].items.filter(i => i.kind === "user" && i.text.startsWith("Väntar"));
        assert.deepEqual(waiting.map(i => [i.text, i.status, i.images.length]), [["Väntar ett", "uncertain", 1], ["Väntar två", "uncertain", 2]]);
        assert.equal(after[ids.working].thread.unsent, 2);
        if (trusted.length) assert.deepEqual(rows(place.home, "SELECT * FROM trusted ORDER BY 1"), trusted);

        // The conversation goes on where it was, and a doubtful message can be sent after a look.
        const me = talk(server, place.project);
        await server.call("POST", "trust", { cwd: place.project });
        await me.say(ids.question, "fortsätt");
        assert.equal((await me.rest(ids.question)).session, before[ids.question].thread.session);
        await server.call("POST", `threads/${ids.working}/again`, { uuid: waiting[1].uuid, confirm_uncertain: true });
        await me.rest(ids.working);
        const again = await me.row(ids.working, "Väntar två");
        assert.deepEqual([again.status, again.images.length], ["read", 2]);
        // Once more, now with nothing to settle.
        const later = await shown(server);
        await server.quit();
        server = await running(t, NEW, place);
        assert.deepEqual(changes(later, await shown(server)), []);
        await server.quit();
        whole(place.home);
      });
    }
    test(`${old}, closed at rest: nothing at all changes`, async t => {
      const place = scratch(t);
      let server = await running(t, old, place);
      await fill(server, place.project, { busy: false, turns: 5 });
      const before = await shown(server);
      await server.quit();
      server = await running(t, NEW, place);
      assert.deepEqual(changes(before, await shown(server)), []);
    });
  }
});

describe("new back to old", { concurrency: 3 }, () => {
  for (const old of Object.keys(OLD)) {
    test(`${old} shows all that was done in the new one, and the new one all that was then done in it`, async t => {
      const place = scratch(t);
      let server = await running(t, old, place);
      const first = await fill(server, place.project, { turns: 5 });
      await server.kill();
      server = await running(t, NEW, place);
      const second = await fill(server, place.project, { turns: 5 });
      let me = talk(server, place.project);
      await me.say(first.pictures, "Skrivet i nya " + TEXT, PICTURES);
      await me.rest(first.pictures);
      const name = "Ett eget namn som är längre än de sjuttio tecken en ny tråd får av sin text, och ändå mitt";
      await me.patch(first.long, { title: name });
      await me.patch(first.failed, { archived: true });
      const before = await shown(server);
      await server.kill();

      server = await running(t, old, place);
      const back = await shown(server);
      const cut = [...cutOff(first), ...cutOff(second)];
      assert.deepEqual(changes(before, back, cut, true), []);
      assert.equal(back[first.long].thread.title, name);
      me = talk(server, place.project);
      await me.say(first.long, "Skrivet i gamla igen", [PICTURES[1]]);
      await me.rest(first.long);
      const third = await me.whole("Ny tråd i gamla");
      const latest = await shown(server);
      await server.quit();

      server = await running(t, NEW, place);
      const last = await shown(server);
      // Only the count of messages to look at is made right again: old versions do not know the uncertain ones.
      const left = changes(latest, last)
        .filter(c => !/: unsent was \d+, is \d+$/.test(c) && !/: user .* status was "failed", is "uncertain"$/.test(c));
      // And those are exactly the ones that were uncertain before the old version had them.
      const unsure = all => Object.values(all).flatMap(({ items }) => items.filter(i => i.status === "uncertain").map(i => i.id)).sort();
      assert.deepEqual(unsure(last), unsure(before));
      // This version follows the branch from now on.
      assert.deepEqual(left.filter(c => !/: branch was null/.test(c)), []);
      for (const { thread, items } of Object.values(last)) {
        assert.equal(thread.unsent, items.filter(i => i.kind === "user" && ["failed", "uncertain"].includes(i.status)).length, thread.title);
      }
      assert.ok(last[third]);
      await server.quit();
      whole(place.home);
    });
  }
});

describe("a backup of the whole folder", { concurrency: 4 }, () => {
  for (const old of Object.keys(OLD)) {
    test(`from a closed ${old} opens the same in both versions, with the same key`, async t => {
      const place = scratch(t);
      const server = await running(t, old, place);
      const ids = await fill(server, place.project, { turns: 5 });
      const before = await shown(server);
      await server.quit();
      for (const version of [old, NEW]) {
        const restored = await running(t, version, clone(t, place));
        assert.deepEqual(changes(before, await shown(restored), cutOff(ids), version === old), [], version);
        assert.equal(restored.token, server.token);
        await restored.quit();
      }
    });
    test(`from a closed new one opens in ${old}`, async t => {
      const place = scratch(t);
      const server = await running(t, NEW, place);
      const ids = await fill(server, place.project, { turns: 5 });
      const before = await shown(server);
      await server.quit();
      const restored = await running(t, old, clone(t, place));
      assert.deepEqual(changes(before, await shown(restored), cutOff(ids), true), []);
    });
  }
});

describe("an upgrade that goes wrong", { concurrency: 4 }, () => {
  for (const old of Object.keys(OLD)) {
    test(`cut off anywhere in the first start on data from ${old}, both versions still open all of it`, async t => {
      const place = scratch(t);
      const server = await running(t, old, place);
      const ids = await fill(server, place.project, { turns: 5 });
      const before = await shown(server);
      await server.kill();
      const { styrd, fake } = await build(NEW);
      for (const ms of [0, 2, 3, 4, 5, 6, 7, 10, 20]) {
        const cut = clone(t, place);
        const child = spawn(styrd, [], { stdio: "ignore", env: { PATH: process.env.PATH, HOME: cut.user, STYR_HOME: cut.home, STYR_PORT: "0", STYR_CLAUDE: fake } });
        const gone = new Promise(resolve => child.once("exit", resolve));
        await sleep(ms);
        child.kill("SIGKILL");
        await gone;
        for (const version of [NEW, old]) {
          const next = await running(t, version, clone(t, cut));
          assert.deepEqual(changes(before, await shown(next), cutOff(ids), version === old), [], `${version} after ${ms} ms`);
          await next.kill();
        }
      }
    });
  }

  /** Starts the new server and ends it `ms` later. Gives the files it left, with their sizes. */
  const cutAfter = async (place, ms) => {
    const { styrd, fake } = await build(NEW);
    const child = spawn(styrd, [], { stdio: "ignore", env: { PATH: process.env.PATH, HOME: place.user, STYR_HOME: place.home, STYR_PORT: "0", STYR_CLAUDE: fake } });
    const gone = new Promise(resolve => child.once("exit", resolve)), end = performance.now() + ms;
    // A timer is too coarse for the steps of a start.
    while (performance.now() < end) await new Promise(setImmediate);
    child.kill("SIGKILL");
    await gone;
    return fs.readdirSync(place.home).map(file => `${file} ${fs.statSync(path.join(place.home, file)).size}`).join(", ");
  };

  test("cut off anywhere in the very first start, the next one opens as new", async t => {
    const left = new Set();
    for (let ms = 0; ms < 16; ms += 0.2) {
      const place = scratch(t), files = await cutAfter(place, ms);
      left.add(files);
      const server = await running(t, NEW, place);
      const { threads, new_key } = await server.call("GET", "state");
      assert.deepEqual([threads, new_key], [[], false], files);
      await server.kill();
    }
    assert.ok(left.size > 3, "the cuts all came at the same step: " + [...left].join(" | "));
  });

  test("cut off anywhere while a lost key is replaced, the change is still told and nothing is missing", async t => {
    const from = scratch(t), server = await running(t, NEW, from);
    const ids = await fill(server, from.project, { turns: 2 });
    const before = await shown(server);
    await server.kill();
    fs.writeFileSync(path.join(from.home, "token"), "");
    for (let ms = 0; ms < 16; ms += 0.5) {
      const place = clone(t, from), files = await cutAfter(place, ms);
      const next = await running(t, NEW, place);
      assert.equal((await next.call("GET", "state")).new_key, true, files);
      assert.deepEqual(changes(before, await shown(next), cutOff(ids)), [], files);
      await next.kill();
    }
  });

  test("a second server on the same port or the same folder stops before it touches the data", async t => {
    const place = scratch(t);
    const server = await running(t, NEW, place);
    const ids = await fill(server, place.project, { turns: 2 });
    const before = await shown(server);
    const same = await start(t, NEW, place, { env: { STYR_PORT: String(server.port) } });
    assert.match(same.refused, /^Another Styr server is using /);
    const other = await start(t, NEW, place);
    assert.match(other.refused, /^Another Styr server is using /);
    for (const old of Object.keys(OLD)) {
      const older = await start(t, old, place, { env: { STYR_PORT: String(server.port) } });
      assert.match(older.refused, /\d+/, old);
    }
    assert.deepEqual(changes(before, await shown(server)), []);
    assert.equal((await server.thread(ids.question)).state, "needs_you", "the open question still waits");
  });

  test("a damaged database is refused and left byte for byte as it was", async t => {
    const place = scratch(t);
    const server = await running(t, "first 0.3.0", place);
    await fill(server, place.project, { busy: false, turns: 5 });
    await server.quit();
    const whole = fs.readFileSync(path.join(place.home, "styr.db"));
    for (const [what, bytes] of Object.entries({
      "not a database": Buffer.concat([Buffer.alloc(100, 7), whole.subarray(100)]),
      "half of it": whole.subarray(0, whole.length >> 1),
    })) {
      const damaged = clone(t, place), file = path.join(damaged.home, "styr.db");
      fs.writeFileSync(file, bytes);
      const refused = await start(t, NEW, damaged);
      assert.match(refused.refused, /not a database|malformed/, what);
      assert.ok(fs.readFileSync(file).equals(bytes), what + " was changed");
      // Putting the right file back is all it takes.
      fs.writeFileSync(file, whole);
      await (await running(t, NEW, damaged)).quit();
    }
  });

  test("one damaged message closes its own thread only", async t => {
    const place = scratch(t);
    let server = await running(t, "first 0.3.0", place);
    const ids = await fill(server, place.project, { busy: false, turns: 2 });
    await server.quit();
    const db = new DatabaseSync(path.join(place.home, "styr.db"));
    db.prepare("UPDATE items SET data = substr(data, 1, 20) WHERE id = (SELECT min(id) FROM items WHERE thread = ?)").run(ids.long);
    db.close();
    server = await running(t, NEW, place);
    assert.equal((await server.ask("GET", "threads/" + ids.long)).status, 400);
    for (const id of Object.values(ids).filter(id => id !== ids.long)) assert.ok((await server.items(id)).length);
  });
});

test("a separate copy made in the new one is where the old one goes on", async t => {
  const place = scratch(t);
  const git = (...args) => execFileSync("git", ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", ...args], { cwd: place.project, stdio: "pipe" });
  git("init", "-q");
  fs.writeFileSync(path.join(place.project, "file"), "");
  git("add", ".");
  git("commit", "-qm", "First");
  let server = await running(t, NEW, place);
  await server.call("POST", "trust", { cwd: place.project });
  const id = await talk(server, place.project).whole("i en egen kopia", [], { copy: true });
  const { cwd } = await server.thread(id);
  assert.match(cwd, /\.claude\/worktrees\//);
  await server.quit();
  for (const old of Object.keys(OLD)) {
    server = await running(t, old, place);
    const me = talk(server, place.project);
    await me.say(id, "vidare med " + old);
    const { session } = await me.rest(id);
    await until("the agent has read it", async () => (await me.row(id, "vidare med " + old)).status === "read");
    assert.equal((await server.thread(id)).cwd, cwd);
    assert.match(session, /^fake-\d+$/);
    await server.quit();
  }
});
