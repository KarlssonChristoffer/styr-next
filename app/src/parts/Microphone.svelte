<!-- The button that turns the microphone on and off. Only there when this build can hear speech. -->
<script lang="ts">
  import type { Dictation } from "../lib/dictation.svelte";
  import Icon from "./Icon.svelte";

  let { dictation, focus }: { dictation: Dictation; focus: () => void } = $props();
  const label = $derived(dictation.on ? "Stop dictation" : dictation.phase === "working" ? "Discard the last words" : "Dictate");
  function press(e: MouseEvent) {
    if (dictation.on) dictation.stop();
    else if (dictation.phase !== "working") {
      // With the mouse, the words go where the user now looks. With the keyboard, the same key has to stop it.
      if (e.detail) focus();
      dictation.start();
    }
    // The second half of a double click meant to stop must not throw the words away.
    else if (e.detail < 2) dictation.cancel();
  }
</script>

<!-- The cursor stays in the message box when the mouse is used. -->
<button class={["icon-btn", { on: dictation.on }]} onmousedown={(e) => e.preventDefault()} onclick={press} aria-pressed={dictation.on} aria-label={label} title={dictation.phase === "working" ? label : `${label} (Ctrl+D, or hold it while you speak)`}><Icon name="mic" /></button>

<style>
  button { flex: none; order: -1; color: var(--text-2); }
  .on, .on:hover:not(:disabled) { color: var(--red); background: var(--red-bg); }
</style>
