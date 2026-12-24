import type { Picture } from "./styr.svelte";
import type { Item } from "./types";

type Content = { text: string; images: Picture[] };
type Withdrawal = Content & { uuid: string };
type Saved = Content & { revision?: string; pending: Withdrawal[]; creating?: Content };

export const pictures: Record<string, Picture[]> = Object.create(null);
export const drafts = $state<Record<string, string>>({});
export let recoveredFirst = false;

let prefix = "";
let creating: Content | undefined;
const unsaved = new Set<string>();
const stored = new Map<string, { raw: string; revision: string }>();
const pending = new Map<string, Withdrawal[]>();
const receivers = new Map<string, (text: string, images: Picture[]) => void>();

function valid(content: Content) {
  return typeof content?.text === "string" && Array.isArray(content.images) &&
    content.images.every(p => typeof p?.media === "string" && typeof p.data === "string");
}

function current(id: string): Content {
  return { text: drafts[id] ?? "", images: pictures[id] ?? [] };
}

function update(id: string, { text, images }: Content) {
  if (text) drafts[id] = text;
  else delete drafts[id];
  pictures[id] = images;
}

function prepend(message: Content, draft: Content): Content {
  return { text: [message.text, draft.text].filter(Boolean).join("\n"), images: [...message.images, ...draft.images] };
}

// A reload can cancel a queued Web Lock. Keep the last edit in this tab only,
// without touching the shared record or granting ourselves the lock.
export function checkpointDrafts() {
  for (const id of unsaved) {
    try {
      const key = prefix + id;
      const base = stored.get(id);
      if (localStorage.getItem(key) !== (base?.raw ?? null)) continue;
      const draft = id === "new" && creating ? prepend(creating, current(id)) : current(id);
      // Keep references to unchanged images, never a copy of the previous draft.
      const saved: Picture[] = base ? JSON.parse(base.raw).images : [];
      const images = draft.images.map(image => {
        const index = saved.findIndex(p => p.media === image.media && p.data === image.data);
        return index < 0 ? image : index;
      });
      sessionStorage.setItem(key, JSON.stringify({ revision: base?.revision ?? null, text: draft.text, images }));
    } catch {
      // Storage can be full or unavailable. Never evict another draft.
    }
  }
}

// Even a tiny empty checkpoint may exceed sessionStorage quota. Mark the
// cleared revision while this page is active (history writes during pagehide
// are unreliable). Keep message contents out of browser history.
function markCleared(id: string) {
  const base = stored.get(id);
  if (!base || typeof history === "undefined") return;
  try {
    const key = prefix + id;
    if (history.state?.styrCleared?.[key] === base.revision) return;
    const styrCleared = { ...history.state?.styrCleared, [key]: base.revision };
    history.replaceState({ ...history.state, styrCleared }, "");
  } catch {
    // The usual session checkpoint still runs when history is unavailable.
  }
}

function takeClears() {
  const edits = new Map<string, Content>();
  if (typeof history === "undefined" || !history.state?.styrCleared) return edits;
  const { styrCleared, ...rest } = history.state;
  const remaining = { ...styrCleared };
  for (const [key, revision] of Object.entries(styrCleared)) {
    if (!key.startsWith(prefix)) continue;
    delete remaining[key];
    const id = key.slice(prefix.length);
    const base = stored.get(id);
    if (base && revision === base.revision) edits.set(id, { text: "", images: [] });
  }
  try {
    history.replaceState(Object.keys(remaining).length ? { ...rest, styrCleared: remaining } : rest, "");
  } catch {
    // A committed write changes the revision, making the marker obsolete.
  }
  return edits;
}

function resumeEdits() {
  const edits = takeClears();
  let keys: string[] = [];
  try {
    keys = Object.keys(sessionStorage);
  } catch {
    // A disabled session store must not block opening shared drafts.
  }
  for (const key of keys) {
    if (!key.startsWith(prefix)) continue;
    const id = key.slice(prefix.length);
    try {
      const raw = sessionStorage.getItem(key);
      sessionStorage.removeItem(key);
      if (!raw || !id || Object.hasOwn(Object.prototype, id)) continue;
      const { revision, text, images } = JSON.parse(raw);
      const base = stored.get(id);
      if (revision !== (base?.revision ?? null)) continue;
      const saved: Picture[] = base ? JSON.parse(base.raw).images : [];
      const draft = { text, images: images.map((p: Picture | number) => typeof p === "number" ? saved[p] : p) };
      // A later edit supersedes an earlier clear. Issue just one locked save.
      if (valid(draft)) edits.set(id, draft);
    } catch {
      // Ignore a malformed checkpoint and retain the shared draft.
    }
  }
  for (const [id, draft] of edits) {
    if (localStorage.getItem(prefix + id) === (stored.get(id)?.raw ?? null)) void keep(id, draft.text, draft.images);
  }
}

// Use a stable identifier across port changes. Unscoped legacy keys have no proven owner.
export async function openDrafts(token: string) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  prefix = "thread-draft:" + Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("") + ":";
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix)) continue;
    const id = key.slice(prefix.length);
    if (!id || Object.hasOwn(Object.prototype, id)) continue;
    try {
      const raw = localStorage.getItem(key);
      if (!raw) continue;
      const data: Saved = JSON.parse(raw);
      if (!valid(data) || !Array.isArray(data.pending) || !data.pending.every(p => valid(p) && typeof p.uuid === "string")) continue;
      if (data.creating && (id !== "new" || !valid(data.creating))) continue;
      // Older records lack a revision. Identify them without rewriting another window's draft.
      const revision = typeof data.revision === "string" ? data.revision :
        Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(raw)))).join(".");
      stored.set(id, { raw, revision });
      if (data.creating) recoveredFirst = true;
      update(id, data.creating ? prepend(data.creating, data) : data);
      if (data.pending.length) pending.set(id, data.pending);
    } catch {
      // A damaged record must not prevent other threads opening or be silently overwritten.
    }
  }
  resumeEdits();
}

// Serialize competing windows and compare the entire last observed record under the lock.
// Never let an old composer overwrite a newer draft, a pending withdrawal or its recovery.
async function write(id: string, change: (waiting: Withdrawal[]) => boolean) {
  if (!prefix) return false;
  const key = prefix + id;
  const commit = () => {
    try {
      if (localStorage.getItem(key) !== (stored.get(id)?.raw ?? null)) return false;
      return change(pending.get(id) ?? []);
    } catch {
      // Firefox also reports exceptions escaping a lock callback as window errors.
      return false;
    }
  };
  try {
    return await navigator.locks.request(key, commit);
  } catch {
    return false;
  }
}

// Draft, images, interrupted creation and pending UUIDs change in one storage operation.
function save(id: string, content: Content, waiting: Withdrawal[]) {
  const first = id === "new" ? creating : undefined;
  if (content.text || content.images.length || waiting.length || first) {
    const previous = stored.get(id);
    const data = { ...content, pending: waiting, creating: first };
    if (!previous || JSON.stringify({ ...data, revision: previous.revision }) !== previous.raw) {
      const revision = crypto.randomUUID();
      const raw = JSON.stringify({ ...data, revision });
      localStorage.setItem(prefix + id, raw);
      stored.set(id, { raw, revision });
    }
  } else {
    localStorage.removeItem(prefix + id);
    stored.delete(id);
  }
  unsaved.delete(id);
  if (waiting.length) pending.set(id, waiting);
  else pending.delete(id);
  return true;
}

export function keep(id: string, text: string, images: Picture[] = []) {
  update(id, { text, images });
  unsaved.add(id);
  if (!text && !images.length && !(id === "new" && creating)) markCleared(id);
  return write(id, waiting => save(id, current(id), waiting));
}

export function beginCreation(text: string, images: Picture[]) {
  creating = { text, images };
  return keep("new", "");
}

export function endCreation() {
  creating = undefined;
}

// Read the latest text and pictures inside the destination lock. A keystroke can arrive
// between the server's acknowledgement and this lock being granted.
export async function transferNewDraft(id: string) {
  const saved = await write(id, waiting => {
    const draft = current("new");
    save(id, draft, waiting);
    update(id, draft);
    return true;
  });
  return saved && await keep("new", "");
}

export function prepareWithdrawal(id: string, entry: Withdrawal) {
  return write(id, waiting => save(id, current(id), [...waiting.filter(w => w.uuid !== entry.uuid), entry]));
}

export function hasWithdrawals(id: string) {
  return pending.has(id);
}

export function settleWithdrawal(id: string, uuid: string, removed: boolean) {
  return write(id, waiting => {
    const entry = waiting.find(w => w.uuid === uuid);
    if (!entry) return true;
    const draft = removed ? prepend(entry, current(id)) : current(id);
    save(id, draft, waiting.filter(w => w.uuid !== uuid));
    if (removed) {
      update(id, draft);
      receivers.get(id)?.(draft.text, draft.images);
    }
    return true;
  });
}

export async function reconcileWithdrawals(id: string, items: Item[], receipt: (uuid: string) => Promise<boolean>, active?: Set<string>) {
  for (const entry of pending.get(id) ?? []) {
    const { uuid } = entry;
    if (active?.has(uuid)) continue;
    const item = items.find(i => i.kind === "user" && i.uuid === uuid);
    // Cancellation briefly shows "failed" before the DELETE commits. A retry also removes
    // the old UUID, so even a missing item requires a receipt.
    if (item?.kind === "user" && item.status !== "read") continue;
    const removed = !item && await receipt(uuid);
    if (!pending.get(id)?.includes(entry)) continue;
    if (!await settleWithdrawal(id, uuid, removed)) return false;
  }
  return true;
}

export function receiveDraft(id: string, receive: (text: string, images: Picture[]) => void) {
  receivers.set(id, receive);
  return () => { if (receivers.get(id) === receive) receivers.delete(id); };
}

export function returnDraft(id: string, text: string, images: Picture[]) {
  const draft = prepend({ text, images }, current(id));
  const saved = keep(id, draft.text, draft.images);
  receivers.get(id)?.(draft.text, draft.images);
  return saved;
}
