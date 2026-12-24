import type { Picture } from "./styr.svelte";

/** Pictures added but not sent, per thread. Kept while the window is open. */
export const pictures: Record<string, Picture[]> = {};

const PREFIX = "draft:";
/** What is written but not sent, per thread. Survives closing the window. */
export const drafts = $state<Record<string, string>>(
  Object.fromEntries(Object.keys(localStorage).filter((k) => k.startsWith(PREFIX)).map((k) => [k.slice(PREFIX.length), localStorage[k]])),
);

export function keep(id: string, text: string) {
  if (text) {
    drafts[id] = text;
    localStorage.setItem(PREFIX + id, text);
  } else {
    delete drafts[id];
    localStorage.removeItem(PREFIX + id);
  }
}

// A window can close before POST /threads has answered. Never replay a possibly accepted request.
const interrupted = localStorage.getItem("creating");
if (interrupted) {
  keep("new", [interrupted, drafts.new].filter(Boolean).join("\n"));
  localStorage.removeItem("creating");
}
export const recoveredFirst = Boolean(interrupted);

// A withdrawal or failed send can finish after its original composer has been destroyed.
type Receiver = (text: string, images: Picture[]) => void;
const receivers = new Map<string, Receiver>();

export function receiveDraft(id: string, receive: Receiver) {
  receivers.set(id, receive);
  return () => { if (receivers.get(id) === receive) receivers.delete(id); };
}

export function returnDraft(id: string, text: string, images: Picture[]) {
  const receive = receivers.get(id);
  if (receive) return receive(text, images);
  keep(id, [text, drafts[id]].filter(Boolean).join("\n"));
  pictures[id] = [...images, ...(pictures[id] ?? [])];
}
