import { joined } from "./dictation.svelte";
import { draftChanged, drafts, keep, pictures, preserveConflict } from "./drafts.svelte";

/**
 * Writes at the cursor, as typing does: nothing else in the box changes, and undo takes back only these words. Only for when
 * the box or nothing has the focus. Moving it away from a button and back would count as choosing that button again.
 */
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
  // Nothing had the focus, so the next Enter must not reach anything either.
  if (from !== box) box.blur();
}

/** Adds words to a draft whose message box is not on the screen. `left` is where the cursor was, and moves along. */
export function deliver(name: string, words: string, left: { text: string; at: number }) {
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
