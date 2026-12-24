// Moving to the new Styr on a full or read-only disk: node --test tests/upgrade-disk.test.mjs
// Linux only. Runs itself again with mounts of its own, so the small disks exist for nobody else and go with it.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { changes, crowded, cutOff, fill, mount, NEW, scratch, shown, start, talk } from "./upgrade-kit.mjs";

const OLD = "first 0.3.0";

if (!process.env.STYR_OWN_MOUNTS) {
  test("an upgrade on a full or read-only disk", { skip: process.platform !== "linux" && "needs Linux namespaces" }, async () => {
    const { NODE_TEST_CONTEXT, ...env } = process.env;
    const child = spawn("unshare", ["-Urm", process.execPath, "--no-warnings", "--test-reporter=spec", fileURLToPath(import.meta.url)],
      { stdio: ["ignore", "pipe", "inherit"], env: { ...env, STYR_OWN_MOUNTS: "1" } });
    let said = "";
    child.stdout.on("data", d => { said += d; });
    const code = await new Promise((resolve, reject) => { child.once("close", resolve); child.once("error", reject); });
    assert.equal(code, 0, said);
  });
} else {
  /** Data from the old version, once. */
  const data = async t => {
    const place = scratch(t);
    const server = await start(t, OLD, place);
    const ids = await fill(server, place.project, { turns: 5 });
    const before = await shown(server);
    await server.quit();
    return { place, ids, before };
  };

  test("a full disk stops the first start, and with room again nothing is missing", async t => {
    const { place: from, ids, before } = await data(t);
    for (const left of [0, 1, 2, 4, 8, 12, 16, 20, 30]) {
      const { place, crowd, room } = crowded(t, from, left);
      crowd();
      const stopped = await start(t, NEW, place);
      if (stopped.quit) await stopped.kill();
      else assert.match(stopped.said, /disk I\/O error|disk is full|No space left/, `${left} pages left`);
      room();
      const server = await start(t, NEW, place);
      assert.equal(server.refused, undefined);
      assert.deepEqual(changes(before, await shown(server), cutOff(ids)), [], `${left} pages left`);
      await server.kill();
    }
  });

  test("a disk that fills up refuses a message with the reason and takes it when there is room", async t => {
    const { place: from, ids } = await data(t);
    const { place, crowd, room } = crowded(t, from, 0);
    const server = await start(t, NEW, place);
    crowd();
    const message = { uuid: crypto.randomUUID(), text: "Får inte plats", images: [] };
    const refused = await server.ask("POST", `threads/${ids.pictures}/send`, message);
    assert.equal(refused.status, 400);
    assert.match((await refused.json()).error, /disk is full/);
    room();
    // The very same request, as the window sends it again.
    assert.equal((await server.ask("POST", `threads/${ids.pictures}/send`, message)).status, 200);
    const me = talk(server, place.project);
    await me.rest(ids.pictures);
    assert.equal((await me.row(ids.pictures, message.text)).status, "read");
  });

  test("a read-only database is refused with the reason and left as it was", async t => {
    const { place } = await data(t);
    const file = path.join(place.home, "styr.db"), bytes = fs.readFileSync(file);
    mount(t, file, "--bind", file, file);
    execFileSync("mount", ["-o", "remount,ro,bind", file]);
    assert.match((await start(t, NEW, place)).refused, /styr\.db.*(readonly database|Read-only file system)/);
    assert.ok(fs.readFileSync(file).equals(bytes));
  });
}
