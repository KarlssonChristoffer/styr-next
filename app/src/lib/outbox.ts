import { sameDraft } from "./drafts.svelte";
import { pack, stagePicture, unpack } from "./pictureStore";
import type { Outgoing } from "./styr.svelte";

// Only unconfirmed messages. On restart let the server reconcile UUIDs before offering a manual retry.
// A window stays with one server until reload. Unscoped outgoing:* records come in through `takeOver` alone.
let prefix = "";
const UNCONFIRMED = "Check the thread before trying again";
/** When the last message was written. Storage has no order of its own, so each record says where it belongs. */
let last = 0;

export function remember(thread: string, message: Outgoing): boolean {
  if (!prefix) return false;
  // Never the same twice, and never back in time if the clock is.
  last = Math.max(Date.now(), last + 1);
  try {
    const key = prefix + message.uuid;
    // A stale composer must not overwrite an attempt that moved to a new ID.
    const saved = localStorage.getItem(key);
    if (saved && JSON.parse(saved).message.uuid !== message.uuid) return false;
    localStorage.setItem(key, pack({ thread, message, at: last }));
    return true;
  } catch {
    // Large attachments can exceed the webview quota. Delivery can still continue in this window.
    return false;
  }
}

export function isSaved(uuid: string): boolean {
  return !!prefix && localStorage.getItem(prefix + uuid) !== null;
}

// Keep the storage key fixed so a crash cannot leave two sendable records.
// Tabs retrying the same immutable attempt derive the same successor even
// when the browser still shows an older localStorage snapshot.
export async function restart(thread: string, out: Outgoing): Promise<Outgoing | null> {
  const slot = out.slot ?? out.uuid;
  const key = prefix + slot;
  const bytes = new TextEncoder().encode(JSON.stringify([prefix, thread, out.uuid, out.text, out.images.map(p => [p.media, p.data])]));
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  hash[6] = 0x80 | (hash[6] & 15);
  hash[8] = 0x80 | (hash[8] & 63);
  const uuid = Array.from(hash.slice(0, 16), (b, i) => ([4, 6, 8, 10].includes(i) ? "-" : "") + b.toString(16).padStart(2, "0")).join("");
  return navigator.locks.request(key, () => {
    const raw = localStorage.getItem(key);
    if (!raw) return null;
    const record = unpack(raw);
    const old = record.message;
    if (record.thread !== thread || old.uuid !== out.uuid || !sameDraft(old, out)) return null;
    const message = { uuid, slot, text: out.text, images: out.images, error: null };
    localStorage.setItem(key, pack({ ...record, message }));
    return message;
  });
}

export function forgetSaved(uuid: string, slot = uuid) {
  if (!prefix) return;
  const key = prefix + slot;
  const raw = localStorage.getItem(key);
  if (raw && JSON.parse(raw).message?.uuid === uuid) localStorage.removeItem(key);
}

export function restore(scope: string): Record<string, Outgoing[]> {
  prefix = "server-outgoing:" + scope + ":";
  const found: { thread: string; message: Outgoing; at: number }[] = [];
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix)) continue;
    try {
      const { thread, message, at } = unpack(localStorage[key]);
      if (typeof thread !== "string" || Object.hasOwn(Object.prototype, thread) || typeof message.uuid !== "string" || key !== prefix + (message.slot ?? message.uuid) || typeof message.text !== "string" || !Array.isArray(message.images)) continue;
      message.error = UNCONFIRMED;
      // Records from before `at` was saved are older than all that have it.
      found.push({ thread, message, at: typeof at === "number" ? at : 0 });
    } catch {
      // A damaged record must not prevent the window opening.
    }
  }
  found.sort((a, b) => a.at - b.at);
  last = Math.max(last, found.at(-1)?.at ?? 0);
  // A plain object: Svelte does not follow changes in one without a prototype, and the window would not show them.
  const box: Record<string, Outgoing[]> = {};
  for (const { thread, message } of found) (box[thread] ??= []).push(message);
  return box;
}

/**
 * Moves an unconfirmed message from a record of an earlier version or key to this server's, under the same ID, so the server
 * still knows it if it did arrive. `still` and `moved` as for `adopt` in drafts.svelte.ts. Null when it could not be moved.
 */
export async function takeOver(thread: string, message: Outgoing, at: unknown, still: () => boolean, moved: () => void): Promise<Outgoing | "gone" | null> {
  if (!prefix) return null;
  for (const image of message.images) await stagePicture(image.data);
  const { uuid, text, images } = message;
  const slot = message.slot ?? uuid;
  const key = prefix + slot;
  try {
    return await navigator.locks.request(key, () => {
      if (!still()) return "gone";
      const raw = localStorage.getItem(key);
      if (raw) {
        // Saved here before the window closed. Another message under the same ID is never written over.
        const saved = unpack(raw);
        if (saved.thread !== thread || saved.message.uuid !== uuid || !sameDraft(saved.message, message)) return null;
        moved();
        return "gone";
      }
      const kept = { ...(message.slot ? { slot } : {}), uuid, text, images, error: null };
      localStorage.setItem(key, pack({ thread, message: kept, ...(typeof at === "number" ? { at } : {}) }));
      moved();
      return { ...kept, error: UNCONFIRMED };
    });
  } catch {
    return null;
  }
}
