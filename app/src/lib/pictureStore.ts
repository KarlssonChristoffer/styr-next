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

// A duplicated tab inherits sessionStorage. Only the document holding the
// pin lock may release that pin. The duplicate registers its own reference.
const owned = new Map<string, () => void>();
const references = (raw: string) => [...raw.matchAll(/"picture":"([0-9a-f-]+)"/g)].map(m => m[1]);

function releasePin(pin?: string) {
  if (!pin) return;
  const release = owned.get(pin);
  if (!release) return;
  owned.delete(pin);
  release();
  localStorage.removeItem(pin);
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
    const ids = JSON.stringify(references(raw));
    if (await ownPin(pin)) {
      if (localStorage.getItem(pin) !== ids) localStorage.setItem(pin, ids);
    } else {
      const picturePin = crypto.randomUUID();
      const next = pinPrefix + picturePin;
      localStorage.setItem(next, ids);
      sessionStorage.setItem(key, JSON.stringify({ ...JSON.parse(raw), picturePin }));
      await ownPin(next);
    }
  }
}

export function forgetCheckpoint(key: string) {
  const pin = pinOf(sessionStorage.getItem(key));
  sessionStorage.removeItem(key);
  releasePin(pin);
}

export function checkpoint(key: string, value: object) {
  const old = pinOf(sessionStorage.getItem(key));
  const raw = JSON.stringify(value);
  // A second inline image may exceed the remaining quota even below 5 MiB.
  if (raw.length < 5 * 1024 * 1024) {
    try {
      sessionStorage.setItem(key, raw);
      releasePin(old);
      return;
    } catch (error) {
      if (!byData.size) throw error;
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
    if (localStorage.getItem(pin) === JSON.stringify(ids)) {
      sessionStorage.setItem(key, saved);
      return;
    }
    const next = crypto.randomUUID();
    saved = pack({ ...value, picturePin: next });
    pin = pinPrefix + next;
  }
  try {
    localStorage.setItem(pin, JSON.stringify(ids));
  } catch {
    // At quota the tab can still use its staged bytes. restorePins retries
    // publication on reload before collection. Missing bytes stay visible.
    sessionStorage.setItem(key, saved);
    releasePin(old);
    return;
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
}

export class MissingPicture extends Error {}

export function unpack(raw: string, allowMissing = false) {
  return JSON.parse(raw, (key, v) => {
    if (key !== "data" || typeof v?.picture !== "string") return v;
    const data = byId.get(v.picture);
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
            const ids = JSON.parse(storage.getItem(key) ?? "[]");
            if (Array.isArray(ids) && ids.every(id => typeof id === "string")) {
              for (const id of ids) pinned.add(id);
            } else collect = false;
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
