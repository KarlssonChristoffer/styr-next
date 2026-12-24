import { joined } from "./dictation.svelte";
import { draftChanged, drafts, keep, pictures, preserveConflict } from "./drafts.svelte";

/** Writes at the cursor, as typing does: nothing else in the box changes, and undo takes back only these words. */
export function insert(box: HTMLTextAreaElement, words: string) {
  // After a selection, never in place of it. Speaking must not delete anything.
  const at = box.selectionEnd;
  const text = joined(box.value.slice(0, at), words, box.value.slice(at));
  if (!text) return;
  const from = document.activeElement;
  box.focus({ preventScroll: true });
  box.setSelectionRange(at, at);
  // Deprecated, but the only way to add text that keeps the box's undo history. It writes wherever the focus is.
  if (document.activeElement !== box || !document.execCommand("insertText", false, text)) {
    box.setRangeText(text, at, at, "end");
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }));
  }
  // The next Enter belongs to whatever had the focus, or to nothing.
  if (from === box) return;
  if (from instanceof HTMLElement && from !== document.body) from.focus({ preventScroll: true });
  else box.blur();
}

/** The message boxes on the screen, by the draft they show. */
const boxes = new Map<string, (words: string) => boolean>();
export function showing(name: string, place: (words: string) => boolean) {
  boxes.set(name, place);
  return () => {
    if (boxes.get(name) === place) boxes.delete(name);
  };
}

/** For words that come after the user has left the thread they were spoken in. They never go to another one. */
export function deliver(name: string, words: string, left: { text: string; at: number }) {
  const place = boxes.get(name);
  if (place) return place(words);
  const text = drafts[name] ?? "";
  const at = text === left.text ? left.at : text.length;
  const added = joined(text.slice(0, at), words, text.slice(at));
  left.text = text.slice(0, at) + added + text.slice(at);
  left.at = at + added.length;
  void keep(name, left.text, pictures[name] ?? []).then((saved) => {
    if (!saved && draftChanged(name)) preserveConflict(name);
  });
  return true;
}
