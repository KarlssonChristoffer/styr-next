import type { Outgoing } from "./styr.svelte";

// Only unconfirmed messages. On restart let the server reconcile UUIDs before offering a manual retry.
const prefix = "outgoing:";

export function remember(thread: string, message: Outgoing): boolean {
  try {
    localStorage.setItem(prefix + message.uuid, JSON.stringify({ thread, message }));
    return true;
  } catch {
    // Large attachments can exceed the webview quota. Delivery can still continue in this window.
    return false;
  }
}

export function forgetSaved(uuid: string) {
  localStorage.removeItem(prefix + uuid);
}

export function restore(): Record<string, Outgoing[]> {
  const box: Record<string, Outgoing[]> = Object.create(null);
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix)) continue;
    try {
      const { thread, message } = JSON.parse(localStorage[key]);
      if (typeof thread !== "string" || key !== prefix + message.uuid || typeof message.text !== "string" || !Array.isArray(message.images)) continue;
      message.error = "Kontrollera tråden innan du försöker igen";
      (box[thread] ??= []).push(message);
    } catch {
      // A damaged record must not prevent the window opening.
    }
  }
  return box;
}
