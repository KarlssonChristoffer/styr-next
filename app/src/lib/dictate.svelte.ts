import { flushSync, onMount } from "svelte";
import { Dictation } from "./dictation.svelte";
import { checkpointDrafts } from "./drafts.svelte";
import { deliver, insert, showing } from "./spoken";
import type { SpeechSource } from "./speech";
import { styr } from "./styr.svelte";

/** Held longer than this, the key works as long as it is down. A shorter press turns the microphone on or off. */
const HOLD = 400;

/**
 * Dictation for the message box that calls this while it is set up: the key, the focus, and what ends a recording. It only
 * ever adds words to the draft `name`. Nothing here sends or answers, and nothing here knows how the button or sign looks.
 */
export function dictate(source: SpeechSource, name: string, box: () => HTMLTextAreaElement) {
  const dictation = new Dictation(source);
  let held: number | undefined;
  let escaping = false;
  let composing = false;

  /** The user is writing somewhere else, or cannot reach the box. Words must not end up there or pull the focus away. */
  function away() {
    const at = document.activeElement;
    return styr.listing || !!document.querySelector("dialog[open]") || (at !== box() && !!at?.matches("input, textarea, select, [contenteditable]"));
  }
  function place(words: string) {
    if (composing || away()) return false;
    insert(box(), words);
    return true;
  }
  const take = (e: Event) => (e.preventDefault(), e.stopImmediatePropagation());
  function down(e: KeyboardEvent) {
    if (e.key === "Escape" && (dictation.on || dictation.phase === "working" || (escaping && e.repeat))) {
      // Only the microphone. The same press, held, must not go on to stop the agent.
      take(e);
      if (e.repeat) return;
      escaping = true;
      dictation.cancel();
    } else if (e.key === "Enter" && !e.shiftKey && !e.isComposing && dictation.busy && e.target === box()) {
      // The message is not whole yet. This press ends the speaking, and a new one sends.
      take(e);
      if (!e.repeat) dictation.stop();
    } else if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "d") {
      take(e);
      if (e.repeat) return;
      if (dictation.on) return dictation.stop();
      if (away()) return;
      if (document.activeElement === document.body) box().focus({ preventScroll: true });
      held = e.timeStamp;
      dictation.start();
    }
  }
  function up(e: KeyboardEvent) {
    if (e.key === "Escape") escaping = false;
    if (held === undefined || !(e.key.toLowerCase() === "d" || e.key === "Control" || e.key === "Meta")) return;
    if (e.timeStamp - held >= HOLD) dictation.stop();
    held = undefined;
  }
  function blurred() {
    // The release goes to another window. An opening microphone can itself have brought up a question from the system.
    if (held !== undefined && dictation.phase === "listening") dictation.stop();
    held = undefined;
    escaping = false;
  }
  /** After the event, when the focus has reached its new place. */
  const later = () => setTimeout(() => dictation.flush());

  $effect(() => {
    if (styr.listing) dictation.stop();
    else later();
  });
  // One microphone, one window. The others let go when one starts.
  let windows: BroadcastChannel | undefined;
  $effect(() => {
    if (dictation.on) windows?.postMessage("start");
  });
  onMount(() => {
    windows = new BroadcastChannel("styr-dictation");
    windows.onmessage = () => dictation.stop();
    dictation.place = place;
    const hide = showing(name, place);
    // Gone from the window's own state before the cleanup.
    const element = box();
    const listeners = new AbortController();
    const { signal } = listeners;
    window.addEventListener("keydown", down, { capture: true, signal });
    window.addEventListener("keyup", up, { capture: true, signal });
    window.addEventListener("blur", blurred, { signal });
    window.addEventListener("focusin", later, { signal });
    window.addEventListener("focusout", later, { signal });
    window.addEventListener("pagehide", closing, { signal });
    window.addEventListener("compositionstart", () => (composing = true), { signal });
    window.addEventListener("compositionend", () => ((composing = false), later()), { signal });
    document.addEventListener("visibilitychange", () => document.hidden && dictation.stop(), { signal });
    return () => {
      listeners.abort();
      windows?.close();
      hide();
      // The microphone closes with the thread. What was said there still goes there.
      const left = { text: element.value, at: element.selectionEnd };
      dictation.place = (words) => deliver(name, words, left);
      dictation.stop();
      dictation.flush();
    };
  });
  /** The window is going away. What can be read on the screen goes to the draft. */
  function closing() {
    const rest = [...dictation.waiting, dictation.guess];
    dictation.waiting = [];
    dictation.cancel();
    for (const words of rest) insert(box(), words);
    if (!rest.some((words) => words.trim())) return;
    // The window may already have saved its drafts, since the order between listeners on it is not given.
    flushSync();
    checkpointDrafts();
  }

  return dictation;
}
