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

function pinOf(raw: string | null) {
  if (!raw) return;
  try {
    const pin = JSON.parse(raw)?.picturePin;
    if (typeof pin === "string" && /^[0-9a-f-]{36}$/.test(pin)) return pinPrefix + pin;
  } catch {
    // Older or damaged checkpoints have no usable pin.
  }
}

export function forgetCheckpoint(key: string) {
  const pin = pinOf(sessionStorage.getItem(key));
  sessionStorage.removeItem(key);
  if (pin) localStorage.removeItem(pin);
}

export function checkpoint(key: string, value: object) {
  const old = pinOf(sessionStorage.getItem(key));
  const raw = JSON.stringify(value);
  let saved = raw;
  let pin;
  if (raw.length >= 5 * 1024 * 1024) {
    const picturePin = crypto.randomUUID();
    saved = pack({ ...value, picturePin });
    const ids = [...saved.matchAll(/"picture":"([0-9a-f-]+)"/g)].map(m => m[1]);
    if (ids.length) {
      pin = pinPrefix + picturePin;
      localStorage.setItem(pin, JSON.stringify(ids));
    }
  }
  try {
    sessionStorage.setItem(key, saved);
  } catch (error) {
    if (pin) localStorage.removeItem(pin);
    throw error;
  }
  if (old) localStorage.removeItem(old);
}

export class MissingPicture extends Error {}

export function unpack(raw: string) {
  return JSON.parse(raw, (key, v) => {
    if (key !== "data" || typeof v?.picture !== "string") return v;
    const data = byId.get(v.picture);
    if (!data) throw new MissingPicture("Missing saved picture");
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
  if (typeof indexedDB === "undefined" || !navigator.locks) return;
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
          for (const id of JSON.parse(storage.getItem(key) ?? "[]")) pinned.add(id);
          continue;
        }
        if (!key.startsWith("thread-draft:" + scope + ":") && !key.startsWith("server-outgoing:" + scope + ":")) continue;
        for (const match of (storage.getItem(key) ?? "").matchAll(/"picture":"([0-9a-f-]+)"/g)) used.add(match[1]);
      }
      await transaction(db, store => {
        const cursor = store.openCursor();
        cursor.onsuccess = () => {
          const row = cursor.result;
          if (!row) return;
          const id = String(row.key);
          if (used.has(id)) cache(id, row.value);
          else if (lock && !pinned.has(id)) row.delete();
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
