import type { Picture } from "./styr.svelte";
import type { Item } from "./types";

type Content = { text: string; images: Picture[] };
type Withdrawal = Content & { uuid: string };
type Saved = Content & { pending: Withdrawal[]; creating?: Content };

export const pictures: Record<string, Picture[]> = Object.create(null);
export const drafts = $state<Record<string, string>>({});
export let recoveredFirst = false;

let prefix = "";
let creating: Content | undefined;
const stored = new Map<string, string>();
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

// Use a stable identifier across port changes. Unscoped legacy keys have no proven owner.
export async function openDrafts(token: string) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  const scope = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
  prefix = "thread-draft:" + scope + ":";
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
      stored.set(id, raw);
      if (data.creating) recoveredFirst = true;
      update(id, data.creating ? prepend(data.creating, data) : data);
      if (data.pending.length) pending.set(id, data.pending);
    } catch {
      // A damaged record must not prevent other threads opening or be silently overwritten.
    }
  }
  return scope;
}

// Serialize competing windows and compare the entire last observed record under the lock.
// Never let an old composer overwrite a newer draft, a pending withdrawal or its recovery.
async function write(id: string, change: (waiting: Withdrawal[]) => boolean) {
  if (!prefix) return false;
  const key = prefix + id;
  const commit = () => {
    try {
      if (localStorage.getItem(key) !== (stored.get(id) ?? null)) return false;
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
    const raw = JSON.stringify({ ...content, pending: waiting, creating: first });
    if (raw !== stored.get(id)) localStorage.setItem(prefix + id, raw);
    stored.set(id, raw);
  } else {
    localStorage.removeItem(prefix + id);
    stored.delete(id);
  }
  if (waiting.length) pending.set(id, waiting);
  else pending.delete(id);
  return true;
}

export function keep(id: string, text: string, images: Picture[] = []) {
  update(id, { text, images });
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

export function hasWithdrawals(id: string, uuid?: string) {
  return uuid === undefined ? pending.has(id) : !!pending.get(id)?.some(w => w.uuid === uuid);
}

/** With `expected`, only that saved copy is settled. A newer one of the same message can come before the lock is granted. */
export function settleWithdrawal(id: string, uuid: string, removed: boolean, expected?: Withdrawal) {
  return write(id, waiting => {
    const entry = waiting.find(w => w.uuid === uuid);
    if (!entry || (expected && entry !== expected)) return true;
    const draft = removed ? prepend(entry, current(id)) : current(id);
    save(id, draft, waiting.filter(w => w.uuid !== uuid));
    if (removed) {
      update(id, draft);
      receivers.get(id)?.(draft.text, draft.images);
    }
    return true;
  });
}

/** `items` must be one whole answer from the server. With news applied it can show half a move, where the message is missing. */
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
    if (!await settleWithdrawal(id, uuid, removed, entry)) return false;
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
