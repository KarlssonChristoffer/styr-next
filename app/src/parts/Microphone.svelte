<!-- The button that turns the microphone on and off. Only looks: `press` decides what it does. -->
<script lang="ts">
  import type { Dictation } from "../lib/dictation.svelte";
  import Icon from "./Icon.svelte";

  let { dictation, focus }: { dictation: Dictation; focus: () => void } = $props();
  const label = $derived(dictation.on ? "Stop dictation" : dictation.phase === "working" ? "Discard the last words" : "Dictate");
</script>

<!-- The cursor stays in the message box when the mouse is used. -->
<button class={["icon-btn", { on: dictation.on }]} onmousedown={(e) => e.preventDefault()} onclick={(e) => dictation.press(e.detail, focus)} aria-pressed={dictation.on} aria-label={label} title={dictation.phase === "working" ? label : `${label} (Ctrl+D, or hold it while you speak)`}><Icon name="mic" /></button>

<style>
  button { flex: none; order: -1; color: var(--text-2); }
  .on, .on:hover:not(:disabled) { color: var(--red); background: var(--red-bg); }
</style>
