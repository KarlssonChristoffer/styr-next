<!-- Says what the microphone is doing. Only looks: lib/dictate.svelte.ts decides everything. -->
<script lang="ts">
  import type { Dictation } from "../lib/dictation.svelte";

  let { dictation }: { dictation: Dictation } = $props();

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
</script>

<div class={["dictation", dictation.phase]}>
  <strong role="status">{now}</strong>
  {#if dictation.on || dictation.phase === "working"}
    {#if dictation.unplaced}<span class="guess">{dictation.unplaced}</span>{/if}
    <span class="how">{dictation.on ? "Enter to stop" : "Esc to discard"}</span>
  {:else if dictation.waiting.length}
    <span class="guess">{dictation.unplaced}</span>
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
