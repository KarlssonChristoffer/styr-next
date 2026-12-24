<!-- How the find box looks. What it does is in lib/finding.svelte.ts. -->
<script lang="ts">
  import { finding, type Page } from "../lib/finding.svelte";
  import type { Thread } from "../lib/types";
  import Icon from "./Icon.svelte";

  let { thread, transcript, focusComposer }: { thread: Thread; transcript: () => Page; focusComposer: () => void } = $props();
  const find = finding(() => thread, () => transcript(), () => focusComposer());
</script>

<svelte:window onkeydowncapture={find.guard} onkeydown={find.keys} onmousedowncapture={find.again} onclickcapture={find.again} />

{#if find.open}
  <!-- A click on a button leaves the keyboard in the field, so that Enter goes on. -->
  <dialog open class="find" aria-label="Find in thread" onkeydown={find.enter} onmousedown={(e) => (e.target as Element).closest("button") && e.preventDefault()}>
    <label><Icon name="search" /><input bind:this={find.field} bind:value={find.query} placeholder="Find in thread" aria-label="Find in thread" autocomplete="off" spellcheck="false" /></label>
    <span class={["count", { counting: find.counting }]} data-count>{find.count}</span>
    <button class="icon-btn" onclick={() => find.step(-1)} aria-label="Previous match" title="Previous match (Shift+Enter)"><Icon name="up" /></button>
    <button class="icon-btn" onclick={() => find.step(1)} aria-label="Next match" title="Next match (Enter)"><Icon name="down" /></button>
    <button class="icon-btn" onclick={(e) => find.close(false, e)} aria-label="Close and stay here" title="Close and stay here. Escape goes back to where you were."><Icon name="x" /></button>
    <span class="told" role="status">{find.told}</span>
  </dialog>
{/if}

<style>
  /* Above the text instead of over it, so it never hides a match. */
  .find { position: sticky; top: 0; z-index: 2; flex: none; display: flex; align-items: center; gap: 4px; width: 100%; max-width: none; margin: 0; padding: 6px max(24px, (100% - var(--column)) / 2); border: 0; border-bottom: 1px solid var(--line); background: var(--bg); color: var(--text); }
  label { display: flex; align-items: center; gap: 8px; flex: 0 1 400px; min-width: 0; height: 32px; padding: 0 10px; border: 1px solid var(--line); border-radius: var(--r-m); background: var(--surface); color: var(--muted); }
  label:focus-within { border-color: var(--accent); }
  input { flex: 1; min-width: 0; border: 0; background: none; color: var(--text); }
  input::placeholder { color: var(--muted); }
  button { flex: none; }
  .count { flex: none; padding: 0 8px; font-size: 13px; color: var(--text-2); font-variant-numeric: tabular-nums; white-space: nowrap; }
  .count:empty { display: none; }
  .counting { color: var(--muted); animation: late 0.2s 0.2s both; }
  @keyframes late { from { opacity: 0; } }
  .told { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  @media (max-height: 640px) { .find { padding: 4px max(16px, (100% - var(--column)) / 2); } }
</style>
