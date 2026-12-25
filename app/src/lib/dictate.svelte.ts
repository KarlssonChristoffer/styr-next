import { flushSync, onMount, untrack } from "svelte";
import { Dictation, GRACE, type Turn } from "./dictation.svelte";
import { checkpointDrafts, drafts, whenNewDraftMoves } from "./drafts.svelte";
import { deliver, insert } from "./spoken";
import { source } from "./speechSource";
import { styr } from "./styr.svelte";

// What decides over dictation: its keys, where words go, and what ends a recording. It only ever adds words to a draft.
// Nothing here sends or answers, and nothing here knows how the button or the sign looks.

/** Held longer than this, the key works as long as it is down. A shorter press turns the microphone on or off. */
const HOLD = 400;

/** One for each draft. The words of a thread the user has left are still on their way, and its message is still not whole. */
const all = new Map<string, Dictation>();
/** The message box on the screen. */
let shown: { dictation: Dictation; box: () => HTMLTextAreaElement } | undefined;
let held: number | undefined;
let composing = false;
/** Keys whose press was kept here. Its repeats stay here too, until it is let go. */
const taken = new Set<string>();

const windows = typeof document === "undefined" ? undefined : new BroadcastChannel("styr-dictation");
/** The others let go when they hear that this window wants the microphone. It opens once they have. */
const turn: Turn = (go) => {
  const asked = new AbortController();
  let done = () => {};
  windows?.postMessage("mine");
  navigator.locks
    .request("styr-dictation", { signal: asked.signal }, () => new Promise<void>((free) => {
      done = free;
      if (asked.signal.aborted) free();
      else go();
    }))
    .catch(() => {});
  return () => {
    asked.abort();
    done();
  };
};

/** Words go in only when the box or nothing has the focus. Everywhere else the user is doing something of their own. */
function free(box: HTMLTextAreaElement) {
  const at = document.activeElement;
  if (composing || styr.listing || document.querySelector("dialog[open]")) return false;
  // Writing in the box would take away what is selected in the conversation.
  return at === box || ((!at || at === document.body) && !!getSelection()?.isCollapsed);
}
const writing = (el: Element | null) => el !== shown?.box() && !!el?.matches("input, textarea, select, [contenteditable]");

const take = (e: KeyboardEvent) => (e.preventDefault(), e.stopImmediatePropagation(), taken.add(e.key));
function down(e: KeyboardEvent) {
  if (!e.repeat) taken.delete(e.key);
  else if (taken.has(e.key)) return void take(e);
  if (!shown || e.isComposing) return;
  const { dictation, box } = shown;
  // Pressed for the microphone, just as it ended by itself.
  const late = e.timeStamp - dictation.ended < GRACE;
  const busy = dictation.on || dictation.phase === "working";
  if (e.key === "Escape") {
    // Only the microphone, never also the agent.
    if (!busy && !late) return;
    take(e);
    if (busy && !e.repeat) dictation.cancel();
  } else if (e.key === "Enter") {
    // A new line in the box is part of the message.
    if (e.shiftKey && e.target === box()) return;
    // While it is on, Enter means stop wherever the focus is. After that only where it could send half a message or decide.
    if (!(dictation.on || ((busy || late) && !writing(document.activeElement)) || (dictation.busy && e.target === box()))) return;
    take(e);
    if (!e.repeat) dictation.stop();
  } else if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "d" && source.works) {
    take(e);
    if (e.repeat) return;
    if (dictation.on) return dictation.stop();
    if (styr.listing || document.querySelector("dialog[open]") || writing(document.activeElement)) return;
    if (document.activeElement === document.body) box().focus({ preventScroll: true });
    held = e.timeStamp;
    dictation.start();
  }
}
function up(e: KeyboardEvent) {
  taken.delete(e.key);
  if (held === undefined || !(e.key.toLowerCase() === "d" || e.key === "Control" || e.key === "Meta")) return;
  if (e.timeStamp - held >= HOLD) shown?.dictation.stop();
  held = undefined;
}
function blurred() {
  // The release goes to another window. An opening microphone can itself have brought up a question from the system.
  if (held !== undefined && shown?.dictation.phase === "listening") shown.dictation.stop();
  held = undefined;
  taken.clear();
}
function stopAll() {
  for (const dictation of all.values()) dictation.stop();
}
/** After the event, when the focus has reached its new place. */
const later = () => setTimeout(() => shown?.dictation.flush());
/** The window is going away. What can be read on the screen goes to the draft. */
function closing() {
  let some = false;
  for (const dictation of all.values()) {
    const rest = dictation.leave();
    if (!rest) continue;
    some = true;
    if (shown?.dictation === dictation) insert(shown.box(), rest);
    else dictation.place(rest);
  }
  if (!some) return;
  // The window may already have saved its drafts, since the order between listeners on it is not given.
  flushSync();
  checkpointDrafts();
}

// Before any part of the window is made, so that these keys are seen before the question card and the message box.
if (windows) {
  windows.onmessage = stopAll;
  window.addEventListener("keydown", down, true);
  window.addEventListener("keyup", up, true);
  window.addEventListener("blur", blurred);
  window.addEventListener("focusin", later);
  window.addEventListener("focusout", later);
  window.addEventListener("pagehide", closing);
  window.addEventListener("compositionstart", () => (composing = true));
  window.addEventListener("compositionend", () => ((composing = false), later()));
  document.addEventListener("selectionchange", later);
  document.addEventListener("visibilitychange", () => document.hidden && stopAll());
}

// A thread that has just been made takes over what the user was writing, and so also the words still on their way.
whenNewDraftMoves((id) => {
  const it = all.get("new");
  if (!it?.busy || all.get(id)?.busy) return;
  all.delete("new");
  all.set(id, it);
  const text = drafts[id] ?? "";
  const box = shown?.dictation === it ? shown.box() : undefined;
  const left = { text, at: box?.value === text ? box.selectionEnd : text.length };
  places.set(it, left);
  it.place = (words) => deliver(id, words, left);
  it.stop();
  it.flush();
});

/** The dictation of the draft `name`, for the message box that shows it. Called while that box is set up. */
export function dictate(name: string, box: () => HTMLTextAreaElement) {
  let dictation = all.get(name);
  if (!dictation) all.set(name, (dictation = new Dictation(source, turn)));
  const it = dictation;
  $effect(() => {
    if (styr.listing) it.stop();
    else later();
  });
  // Asked at each new connection, since the server may be another one.
  $effect(() => {
    if (styr.link === "on" && !untrack(() => source.works)) untrack(() => source.look?.());
  });
  let left = { text: "", at: 0 };
  onMount(() => {
    // Gone from the window's own state before the cleanup.
    const element = box();
    const back = places.get(it);
    if (it.busy && back && back.text === element.value) element.setSelectionRange(back.at, back.at);
    const here = (shown = { dictation: it, box });
    it.place = (words) => free(element) && (insert(element, words), true);
    return () => {
      if (shown === here) shown = undefined;
      // The microphone closes with the thread, whatever else has happened to its draft.
      it.stop();
      // It went along to a new thread.
      if (all.get(name) !== it) return;
      left = { text: element.value, at: element.selectionEnd };
      places.set(it, left);
      it.place = (words) => deliver(name, words, left);
      // What was said there still goes there, and never to another one.
      it.flush();
    };
  });
  return it;
}
/** Where the cursor was in a box the user has left. */
const places = new WeakMap<Dictation, { text: string; at: number }>();
