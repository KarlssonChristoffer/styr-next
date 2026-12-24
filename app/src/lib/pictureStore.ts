import { prepareCopy, privateCopy } from "./pictureCopy";
// Large attachments need one durable copy across the draft -> outbox handoff.
// Only storage uses references. The network, editor and comparison code see full data.
const byData = new Map<string, string>();
const byId = new Map<string, string>();
let database: IDBDatabase | undefined;

export function pack(value: unknown) {
  return JSON.stringify(value, (key, v) => {
    const id = key === "data" && byData.get(v);
    return id ? { picture: id } : v;
  });
}

// A tab cannot see another tab's sessionStorage. Publish only picture IDs
// before saving references there, so startup collection can respect both.
let pinPrefix = "";
// A fixed, content-free allowance for emergency pins across this origin.
// Replenish only on startup. It never grows with the number of tabs or edits.
const reserveKey = "styr-picture-reserve-v1";
const allowance = " ".repeat(1024);
function reserveSpace() {
  try {
    if (localStorage.getItem(reserveKey) === null) localStorage.setItem(reserveKey, allowance);
    return localStorage.getItem(reserveKey) === allowance;
  } catch {
    return false;
  }
}

function publish(pin: string, ids: string) {
  try {
    localStorage.setItem(pin, ids);
  } catch (error) {
    if (localStorage.getItem(reserveKey) !== allowance) throw error;
    localStorage.removeItem(reserveKey);
    localStorage.setItem(pin, ids);
  }
}

// Pins are the fallback when a tab has no room for its own bytes. Once a tab
// has held a reference, it may have been duplicated, and the duplicate may not
// have run any script yet. Nothing reveals that, so a pin is never removed.
// Each names only pictures that had none, so repeats add nothing.
// Earlier builds do remove their pins, and a tab left open across an update
// still can. Collection respects every pin, but this build relies only on
// those with its own mark, which no earlier build can own.
const pinned = new Set<string>();
const permanent = new Set<string>();
const mark = "keep:";
const references = (raw: string) => [...raw.matchAll(/"picture":"([0-9a-f-]+)"/g)].map(m => m[1]);
// A reference beside its own packed bytes needs no pin.
const unprotected = (raw: string) => [...raw.matchAll(/"picture":"([0-9a-f-]+)"}/g)].map(m => m[1]).filter(id => !permanent.has(id));

function pin(raw: string) {
  const ids = [...new Set(unprotected(raw))];
  if (!ids.length) return;
  publish(pinPrefix + mark + crypto.randomUUID(), JSON.stringify(ids));
  for (const id of ids) permanent.add(id);
}

function readPins() {
  let valid = true;
  // Read again what is really stored, in case something else removed it.
  permanent.clear();
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(pinPrefix)) continue;
    try {
      const value = JSON.parse(localStorage.getItem(key) ?? "[]");
      // Earlier versions also wrote an object while a tab was away.
      const ids = Array.isArray(value) ? value : value?.ids;
      if (!Array.isArray(ids) || !ids.every(id => typeof id === "string")) throw new Error("Invalid picture pin");
      for (const id of ids) {
        pinned.add(id);
        if (key.startsWith(pinPrefix + mark)) permanent.add(id);
      }
    } catch {
      valid = false;
    }
  }
  return valid;
}

/** Whether every picture a checkpoint only refers to has a permanent pin in storage. Adds the pin if there is room. */
export function protect(raw: string) {
  if (!references(raw).length) return true;
  try {
    readPins();
    pin(raw);
    return true;
  } catch {
    return false;
  }
}

export function checkpoint(key: string, value: object) {
  if (privateCopy(key, value, data => byData.get(data))) return;
  const raw = JSON.stringify(value);
  // A second inline image may exceed the remaining quota even below 5 MiB.
  if (raw.length < 5 * 1024 * 1024) {
    try {
      sessionStorage.setItem(key, raw);
      return;
    } catch (error) {
      if (!byData.size && !key.includes(":copy:")) throw error;
    }
  }
  const saved = pack(value);
  sessionStorage.setItem(key, saved);
  try {
    pin(saved);
  } catch {
    // A best-effort record may still recover the bytes on return, but must
    // never tell the editor that it is safe to leave.
    return false;
  }
}

export class MissingPicture extends Error {}

export function unpack(raw: string, allowMissing = false) {
  return JSON.parse(raw, (key, v) => {
    if (key !== "data" || typeof v?.picture !== "string") return v;
    const data = byId.get(v.picture) ?? (v.packed && v);
    if (!data && !allowMissing) throw new MissingPicture("Missing saved picture");
    return data;
  });
}

function cache(id: string, data: string) {
  byData.set(data, id);
  byId.set(id, data);
}

function transaction(db: IDBDatabase, run: (store: IDBObjectStore) => void) {
  return new Promise<void>((resolve, reject) => {
    const tx = db.transaction("pictures", "readwrite");
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error);
    run(tx.objectStore("pictures"));
  });
}

export async function stagePicture(data: string) {
  if (data.length < 1024 * 1024 || byData.has(data)) return;
  await prepareCopy(data);
  if (!database) return;
  // Pinned pictures stay, so attaching the same one again must reuse its record.
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(data)));
  const id = Array.from(digest, b => b.toString(16).padStart(2, "0")).join("");
  try {
    await transaction(database, store => store.put(data, id));
    cache(id, data);
  } catch {
    // Fall back to inline storage. The normal quota warning applies if neither fits.
  }
}

// Pack pictures opened from the shared draft on the first edit or conflict.
// The next checkpoint then holds them in this tab instead of pinning them for good.
export function preparePictures(images: { data: string }[]) {
  for (const { data } of images) if (byData.has(data)) void prepareCopy(data);
}

/** Reads the large pictures these records point to from what was kept under another key. Nothing there is changed. */
export async function borrowPictures(scope: string, raws: string[]) {
  const wanted = new Set(raws.flatMap(references).filter(id => !byId.has(id)));
  if (!wanted.size || typeof indexedDB === "undefined") return;
  try {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open("styr-pictures:" + scope, 1);
      // Nothing was kept there. Do not leave an empty store behind.
      request.onupgradeneeded = () => request.transaction?.abort();
      request.onerror = () => reject(request.error);
      request.onsuccess = () => resolve(request.result);
    });
    try {
      const store = db.transaction("pictures").objectStore("pictures");
      await Promise.all([...wanted].map(id => new Promise<void>((resolve, reject) => {
        const request = store.get(id);
        request.onerror = () => reject(request.error);
        // Only for reading. A new record must point to this server's own copy.
        request.onsuccess = () => {
          if (typeof request.result === "string") byId.set(id, request.result);
          resolve();
        };
      })));
    } finally {
      db.close();
    }
  } catch {
    // The text is still there. The missing picture is told beside it.
  }
}

export async function openPictures(scope: string) {
  pinPrefix = "thread-draft:" + scope + ":picture-pin:";
  if (typeof navigator === "undefined" || !navigator.locks) return;
  let collect = true;
  try {
    collect = readPins();
    // Checkpoints written while a pin could not be saved, or by an earlier build.
    for (const key of Object.keys(sessionStorage)) {
      if (key.startsWith("thread-draft:" + scope + ":") && !protect(sessionStorage.getItem(key) ?? "")) collect = false;
    }
  } catch {
    // Lack of space to register a pin must not prevent reading saved pictures.
    collect = false;
  }
  if (typeof indexedDB === "undefined") return;
  // Do not collect while another tab might have been unable to publish.
  if (!reserveSpace()) collect = false;
  const name = "styr-pictures:" + scope;
  try {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      const request = indexedDB.open(name, 1);
      request.onupgradeneeded = () => request.result.createObjectStore("pictures");
      request.onerror = () => reject(request.error);
      request.onsuccess = () => resolve(request.result);
    });
    // Another open editor may still be about to publish a reference. Only
    // collect orphans on an uncontended start, before accepting new files.
    await navigator.locks.request(name, { ifAvailable: true }, async lock => {
      // Another tab may have pinned more since this one started.
      if (!readPins()) collect = false;
      const used = new Set<string>();
      for (const storage of [localStorage, sessionStorage]) for (const key of Object.keys(storage)) {
        if (!key.startsWith("thread-draft:" + scope + ":") && !key.startsWith("server-outgoing:" + scope + ":")) continue;
        for (const id of references(storage.getItem(key) ?? "")) used.add(id);
      }
      await transaction(db, store => {
        const cursor = store.openCursor();
        cursor.onsuccess = () => {
          const row = cursor.result;
          if (!row) return;
          const id = String(row.key);
          if (used.has(id)) cache(id, row.value);
          else if (lock && collect && !pinned.has(id)) row.delete();
          row.continue();
        };
      });
    });
    await new Promise<void>((resolve, reject) => {
      void navigator.locks.request(name, { mode: "shared" }, () => {
        database = db;
        resolve();
        // Keep the lease until this document is destroyed.
        return new Promise<void>(() => {});
      }).catch(reject);
    });
  } catch {
    // Private browsing may disable IndexedDB. Small inline drafts still work.
  }
}
