import { isPrepared, prepareCopy, privateCopy } from "./pictureCopy";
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

function pinOf(raw: string | null) {
  if (!raw) return;
  try {
    const pin = JSON.parse(raw)?.picturePin;
    if (typeof pin === "string" && /^[0-9a-f-]{36}$/.test(pin)) return pinPrefix + pin;
  } catch {
    // Older or damaged checkpoints have no usable pin.
  }
}

// Pins are the fallback when a tab has no room for its own bytes. Only the
// document holding the pin lock may release that pin.
const owned = new Map<string, () => void>();
const references = (raw: string) => [...raw.matchAll(/"picture":"([0-9a-f-]+)"/g)].map(m => m[1]);

// Every duplicate made while a tab was away names the pin it left with. The
// first to return takes a new pin and parks the old one for a possible twin.
// The second consumes it. Nothing reveals whether a twin exists, so a parked
// pin is never removed just because it has waited.
type Pin = { ids: string[]; parked: boolean };
// Pins that could not be handed over. A twin may still depend on them.
const retained = new Set<string>();

function readPin(raw: string | null): Pin {
  const value = JSON.parse(raw ?? "[]");
  const ids = Array.isArray(value) ? value : value?.ids;
  if (!Array.isArray(ids) || !ids.every(id => typeof id === "string")) throw new Error("Invalid picture pin");
  return { ids, parked: value.state === "parked" };
}

function releasePin(pin?: string) {
  if (!pin) return;
  const release = owned.get(pin);
  if (!release) return;
  owned.delete(pin);
  try {
    if (!retained.delete(pin)) localStorage.removeItem(pin);
  } finally { release(); }
}

async function ownPin(pin: string) {
  return new Promise<boolean>((resolve, reject) => {
    void navigator.locks.request(pin, { ifAvailable: true }, lock => {
      if (!lock) return resolve(false);
      return new Promise<void>(release => {
        owned.set(pin, release);
        resolve(true);
      });
    }).catch(reject);
  });
}

async function restorePins(scope: string) {
  for (const key of Object.keys(sessionStorage)) {
    if (!key.startsWith("thread-draft:" + scope + ":")) continue;
    const raw = sessionStorage.getItem(key);
    const pin = pinOf(raw);
    if (!raw || !pin) continue;
    const ids = references(raw);
    const checkpoint = JSON.parse(raw);
    const navigation = performance.getEntriesByType("navigation")[0] as PerformanceNavigationTiming | undefined;
    const held = await ownPin(pin);
    const current = held ? localStorage.getItem(pin) : null;
    const { ids: known, parked } = readPin(current);
    if (held && navigation?.type === "reload") {
      // The document never left, so no unseen twin was made meanwhile.
      if (JSON.stringify(known) !== JSON.stringify(ids)) publish(pin, JSON.stringify(ids));
      continue;
    }
    // Back, a fresh address and a popup all look the same as a twin's return.
    const picturePin = crypto.randomUUID();
    const next = pinPrefix + picturePin;
    if (held) retained.add(pin);
    publish(next, JSON.stringify(ids));
    try {
      sessionStorage.setItem(key, JSON.stringify({ ...checkpoint, picturePin }));
    } catch (error) {
      localStorage.removeItem(next);
      throw error;
    }
    if (held) {
      if (parked) localStorage.removeItem(pin);
      else if (current !== null) publish(pin, JSON.stringify({ ids: known, state: "parked" }));
      releasePin(pin);
    }
    await ownPin(next);
  }
}

export function forgetCheckpoint(key: string) {
  const pin = pinOf(sessionStorage.getItem(key));
  sessionStorage.removeItem(key);
  releasePin(pin);
}

export function checkpoint(key: string, value: object) {
  const old = pinOf(sessionStorage.getItem(key));
  if (privateCopy(key, value, data => byData.get(data))) {
    releasePin(old);
    return;
  }
  const raw = JSON.stringify(value);
  // A second inline image may exceed the remaining quota even below 5 MiB.
  if (raw.length < 5 * 1024 * 1024) {
    try {
      sessionStorage.setItem(key, raw);
      releasePin(old);
      return;
    } catch (error) {
      if (!byData.size && !key.includes(":copy:")) throw error;
    }
  }
  // Text-only changes can keep a pin even when shared storage is full.
  const picturePin = old && owned.has(old) ? old.slice(pinPrefix.length) : crypto.randomUUID();
  let saved = pack({ ...value, picturePin });
  const ids = references(saved);
  if (!ids.length) {
    sessionStorage.setItem(key, raw);
    releasePin(old);
    return;
  }
  let pin = pinPrefix + picturePin;
  if (pin === old) {
    if (JSON.stringify(readPin(localStorage.getItem(pin)).ids) === JSON.stringify(ids)) {
      sessionStorage.setItem(key, saved);
      return;
    }
    const next = crypto.randomUUID();
    saved = pack({ ...value, picturePin: next });
    pin = pinPrefix + next;
  }
  try {
    publish(pin, JSON.stringify(ids));
  } catch {
    // A best-effort record may still recover the bytes on return, but must
    // never tell the editor that it is safe to leave.
    sessionStorage.setItem(key, saved);
    releasePin(old);
    return false;
  }
  try {
    sessionStorage.setItem(key, saved);
  } catch (error) {
    localStorage.removeItem(pin);
    throw error;
  }
  // This random pin was just created by this document. It can be replaced
  // synchronously in pagehide before the first lock callback ever runs.
  owned.set(pin, () => {});
  void ownPin(pin).then(held => {
    if (!held) owned.delete(pin);
    else if (pinOf(sessionStorage.getItem(key)) !== pin) releasePin(pin);
  }).catch(() => {
    owned.delete(pin);
  });
  releasePin(old);
  void unshare(key, saved, value);
}

// Pictures opened from the shared draft are packed only once a conflict
// needs them. Then drop the pin, unless the record has changed meanwhile.
async function unshare(key: string, saved: string, value: object) {
  const images = "images" in value && Array.isArray(value.images) ? value.images : [];
  const waiting = images.map(p => p?.data).filter(data => byData.has(data) && !isPrepared(data));
  if (!waiting.length) return;
  for (const data of waiting) await prepareCopy(data);
  try {
    if (sessionStorage.getItem(key) === saved && privateCopy(key, value, data => byData.get(data))) releasePin(pinOf(saved));
  } catch {
    // The pin still protects the pictures.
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
  const id = crypto.randomUUID();
  try {
    await transaction(database, store => store.add(data, id));
    cache(id, data);
  } catch {
    // Fall back to inline storage. The normal quota warning applies if neither fits.
  }
}

export async function openPictures(scope: string) {
  pinPrefix = "thread-draft:" + scope + ":picture-pin:";
  if (typeof navigator === "undefined" || !navigator.locks) return;
  let collect = true;
  try {
    await restorePins(scope);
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
      const used = new Set<string>();
      const pinned = new Set<string>();
      for (const storage of [localStorage, sessionStorage]) for (const key of Object.keys(storage)) {
        if (key.startsWith(pinPrefix)) {
          try {
            for (const id of readPin(storage.getItem(key)).ids) pinned.add(id);
          } catch {
            collect = false;
          }
          continue;
        }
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
