<!-- Dictation in the message box: its key, and the sign that says what the microphone is doing. It only ever adds words
     to the draft. Nothing here sends, and nothing here answers a question. -->
<script lang="ts">
  import { flushSync, onMount, tick } from "svelte";
  import type { Dictation } from "../lib/dictation.svelte";
  import { checkpointDrafts } from "../lib/drafts.svelte";
  import { deliver, insert, showing } from "../lib/spoken";
  import { styr } from "../lib/styr.svelte";

  let { dictation, name, box }: { dictation: Dictation; name: string; box: () => HTMLTextAreaElement } = $props();

  const TROUBLE = {
    failed: "Dictation stopped working. Words already in the message box are still there.",
    "no-microphone": "No microphone found. Connect one and try again.",
    refused: "Styr is not allowed to use the microphone. Allow it in the computer's privacy settings and try again.",
  };
  const trouble = $derived(dictation.phase in TROUBLE ? TROUBLE[dictation.phase as keyof typeof TROUBLE] : "");
  const now = $derived(
    dictation.phase === "starting" ? "Opening the microphone"
      : dictation.phase === "listening" ? "Microphone on"
      : dictation.phase === "working" ? "Microphone off. Writing the last words"
      : dictation.waiting.length ? "Microphone off. Go back to the message box to add the words"
      : trouble,
  );

  /** Held longer than this, the key works as long as it is down. A shorter press turns the microphone on or off. */
  const HOLD = 400;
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
    // The props already belong to the next thread when this one is cleaned up.
    const draft = name;
    const hide = showing(draft, place);
    // Bound after this, and gone again before the cleanup.
    let element: HTMLTextAreaElement | undefined;
    void tick().then(() => (element = box()));
    return () => {
      windows?.close();
      hide();
      // The microphone closes with the thread. What was said there still goes there.
      const left = { text: element?.value ?? "", at: element?.selectionEnd ?? 0 };
      dictation.place = (words) => deliver(draft, words, left);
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
</script>

<svelte:window onkeydowncapture={down} onkeyupcapture={up} onblur={blurred} onfocusin={later} onfocusout={later} onpagehide={closing}
  oncompositionstart={() => (composing = true)} oncompositionend={() => ((composing = false), later())} />
<svelte:document onvisibilitychange={() => document.hidden && dictation.stop()} />

<div class={["dictation", dictation.phase]}>
  <strong role="status">{now}</strong>
  {#if dictation.on || dictation.phase === "working"}
    {#if dictation.guess}<span class="guess">{dictation.guess}</span>{/if}
    <span class="how">{dictation.on ? "Enter to stop" : "Esc to discard"}</span>
  {:else if trouble}
    <button class="btn quiet" onclick={() => dictation.cancel()}>Dismiss</button>
  {/if}
</div>

<style>
  .dictation { display: flex; align-items: baseline; gap: 8px; margin: 12px 16px 0; font-size: 13px; color: var(--text-2); }
  .dictation:not(:has(strong:not(:empty))) { margin: 0; }
  strong { flex: none; font-weight: 500; }
  strong:empty { display: none; }
  .failed strong, .no-microphone strong, .refused strong { flex: 1; color: var(--red); }
  .listening strong { color: var(--red); }
  .listening strong::before { content: ""; display: inline-block; width: 8px; height: 8px; margin-right: 8px; border-radius: 50%; background: var(--red); }
  /* The latest words matter most, so a long phrase loses its beginning. */
  .guess { flex: 0 1 auto; min-width: 0; display: flex; justify-content: flex-end; overflow: hidden; white-space: nowrap; color: var(--text); }
  .how { margin-left: auto; flex: none; color: var(--muted); }
</style>
