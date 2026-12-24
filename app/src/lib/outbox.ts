import { pack, unpack } from "./pictureStore";
import type { Outgoing } from "./styr.svelte";

// Only unconfirmed messages. On restart let the server reconcile UUIDs before offering a manual retry.
// A window stays with one server until reload. Never touch unscoped outgoing:* records.
let prefix = "";
/** When the last message was written. Storage has no order of its own, so each record says where it belongs. */
let last = 0;

export function remember(thread: string, message: Outgoing): boolean {
  if (!prefix) return false;
  // Never the same twice, and never back in time if the clock is.
  last = Math.max(Date.now(), last + 1);
  try {
    localStorage.setItem(prefix + message.uuid, pack({ thread, message, at: last }));
    return true;
  } catch {
    // Large attachments can exceed the webview quota. Delivery can still continue in this window.
    return false;
  }
}

export function isSaved(uuid: string): boolean {
  return !!prefix && localStorage.getItem(prefix + uuid) !== null;
}

export function forgetSaved(uuid: string) {
  if (prefix) localStorage.removeItem(prefix + uuid);
}

export function restore(scope: string): Record<string, Outgoing[]> {
  prefix = "server-outgoing:" + scope + ":";
  const found: { thread: string; message: Outgoing; at: number }[] = [];
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix)) continue;
    try {
      const { thread, message, at } = unpack(localStorage[key]);
      if (typeof thread !== "string" || Object.hasOwn(Object.prototype, thread) || key !== prefix + message.uuid || typeof message.text !== "string" || !Array.isArray(message.images)) continue;
      message.error = "Check the thread before trying again";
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
