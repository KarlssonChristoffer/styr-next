import type { Picture } from "./styr.svelte";
import type { Item } from "./types";

type Content = { text: string; images: Picture[] };
type Withdrawal = Content & { uuid: string };
type Saved = Content & { pending: Withdrawal[] };

const PREFIX = "draft:";
export const pictures: Record<string, Picture[]> = Object.create(null);
export const drafts = $state<Record<string, string>>(
  Object.fromEntries(Object.keys(localStorage).filter((k) => k.startsWith(PREFIX)).map((k) => [k.slice(PREFIX.length), localStorage[k]])),
);

let prefix = "";
const pending = new Map<string, Withdrawal[]>();
const receivers = new Map<string, (text: string, images: Picture[]) => void>();

function valid(content: Content) {
  return typeof content?.text === "string" && Array.isArray(content.images) &&
    content.images.every(p => typeof p?.media === "string" && typeof p.data === "string");
}

// The server's key survives port changes. Never put the key itself into localStorage.
export async function openDrafts(token: string) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  prefix = "thread-draft:" + Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("") + ":";
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix)) continue;
    const id = key.slice(prefix.length);
    if (!id || id === "new" || Object.hasOwn(Object.prototype, id)) continue;
    try {
      const data: Saved = JSON.parse(localStorage[key]);
      if (!valid(data) || !Array.isArray(data.pending) || !data.pending.every(p => valid(p) && typeof p.uuid === "string")) continue;
      drafts[id] = data.text;
      pictures[id] = data.images;
      if (data.pending.length) pending.set(id, data.pending);
    } catch {
      // A damaged record must not prevent other threads opening.
    }
  }
}

function current(id: string): Content {
  return { text: drafts[id] ?? "", images: pictures[id] ?? [] };
}

// A single storage write replaces the old draft and all outstanding withdrawals together.
function save(id: string, content: Content, waiting: Withdrawal[]) {
  try {
    const key = prefix + id;
    if (content.text || content.images.length || waiting.length) {
      localStorage.setItem(key, JSON.stringify({ ...content, pending: waiting }));
    } else localStorage.removeItem(key);
    if (waiting.length) pending.set(id, waiting);
    else pending.delete(id);
    return true;
  } catch {
    return false;
  }
}

function update(id: string, { text, images }: Content) {
  if (text) drafts[id] = text;
  else delete drafts[id];
  pictures[id] = images;
}

export function keep(id: string, text: string, images: Picture[] = []) {
  const content = { text, images };
  update(id, content);
  if (id !== "new" && prefix && !save(id, content, pending.get(id) ?? [])) return false;
  // The new-thread composer has no server thread yet. Retire legacy text after a successful scoped write.
  try {
    if (id === "new" && text) localStorage.setItem(PREFIX + id, text);
    else localStorage.removeItem(PREFIX + id);
    if (id === "new" && recoveringFirst) {
      localStorage.removeItem("creating");
      recoveringFirst = false;
    }
    return true;
  } catch {
    return false;
  }
}

export function prepareWithdrawal(id: string, entry: Withdrawal) {
  const waiting = pending.get(id) ?? [];
  if (!prefix) return false;
  return save(id, current(id), [...waiting.filter(w => w.uuid !== entry.uuid), entry]);
}

export function hasWithdrawals(id: string) {
  return pending.has(id);
}

function prepend(message: Content, draft: Content): Content {
  return { text: [message.text, draft.text].filter(Boolean).join("\n"), images: [...message.images, ...draft.images] };
}

// Only a successful receipt or an authoritative thread read may confirm absence.
// Never infer deletion from a socket drop: moving a message also emits a drop.
export function settleWithdrawal(id: string, uuid: string, removed: boolean) {
  const waiting = pending.get(id);
  const entry = waiting?.find(w => w.uuid === uuid);
  if (!entry || !waiting) return true;
  const draft = removed ? prepend(entry, current(id)) : current(id);
  if (!save(id, draft, waiting.filter(w => w.uuid !== uuid))) return false;
  if (removed) {
    update(id, draft);
    receivers.get(id)?.(draft.text, draft.images);
  }
  return true;
}

export async function reconcileWithdrawals(id: string, items: Item[], receipt: (uuid: string) => Promise<boolean>, active?: Set<string>) {
  for (const entry of pending.get(id) ?? []) {
    const { uuid } = entry;
    if (active?.has(uuid)) continue;
    const item = items.find(i => i.kind === "user" && i.uuid === uuid);
    // Cancellation briefly shows "failed" before the DELETE commits. Keep the copy until
    // we see a read, a definitive rejection, or a receipt for the missing UUID.
    if (item?.kind === "user" && item.status !== "read") continue;
    const removed = !item && await receipt(uuid);
    if (!pending.get(id)?.includes(entry)) continue;
    if (!settleWithdrawal(id, uuid, removed)) return false;
  }
  return true;
}

// A window can close before POST /threads has answered. Never replay a possibly accepted request.
const interrupted = localStorage.getItem("creating");
let recoveringFirst = Boolean(interrupted);
if (interrupted) {
  keep("new", [interrupted, drafts.new].filter(Boolean).join("\n"));
}
export const recoveredFirst = Boolean(interrupted);

export function receiveDraft(id: string, receive: (text: string, images: Picture[]) => void) {
  receivers.set(id, receive);
  return () => { if (receivers.get(id) === receive) receivers.delete(id); };
}

export function returnDraft(id: string, text: string, images: Picture[]) {
  const draft = prepend({ text, images }, current(id));
  keep(id, draft.text, draft.images);
  receivers.get(id)?.(draft.text, draft.images);
}
