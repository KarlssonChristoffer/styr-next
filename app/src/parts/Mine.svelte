<!-- What the user wrote, and how far it has come until the agent has read it. -->
<script lang="ts">
  import type { Snippet } from "svelte";
  import { found } from "../lib/found.svelte";
  import Picture from "./Picture.svelte";

  let { text, images = [], sources = [], receipt, whole = false }: { text: string; images?: number[]; sources?: string[]; receipt?: Snippet; whole?: boolean } = $props();
  let open = $state(false);
  /** A search can show all of it. */
  const long = $derived(open || whole);
  const cut = $derived(text.length > 1500 || text.split("\n").length > 18);
  function fold() {
    open = !long;
    if (whole) found.id = 0;
  }
</script>

<div class="mine">
  <div class="box">
    {#if images.length || sources.length}
      <div class="images">
        {#each sources as src, i (i)}<Picture {src} />{/each}
        {#each images as id (id)}<Picture {id} />{/each}
      </div>
    {/if}
    {#if text}<p data-find class={{ cut: cut && !long }}>{text}</p>{/if}
    {#if cut}<button onclick={fold}>{long ? "Show less" : "Show all"}</button>{/if}
  </div>
  {#if receipt}<div class="receipt">{@render receipt()}</div>{/if}
</div>

<style>
  .mine { display: flex; flex-direction: column; align-items: flex-end; }
  .box { max-width: min(88%, 68ch); padding: 12px 16px; border-radius: 16px; background: var(--surface); }
  p { font-size: clamp(15px, 1.05vw, 17px); line-height: 1.5; white-space: pre-wrap; overflow-wrap: anywhere; }
  .cut { max-height: 288px; overflow: hidden; mask-image: linear-gradient(#000 75%, transparent); }
  .box > button { margin-top: 8px; color: var(--muted); font-size: 13px; }
  .box > button:hover { color: var(--text); }
  .images { display: flex; flex-wrap: wrap; gap: 8px; padding: 6px 0; }
  .receipt :global(span) { width: 100%; text-align: right; overflow-wrap: anywhere; }
  .receipt { display: flex; flex-wrap: wrap; justify-content: flex-end; align-items: center; gap: 8px; margin-top: 4px; min-height: 20px; font-size: 13px; color: var(--muted); }
  @media (max-height: 640px) {
    .box { padding: 8px 12px; max-width: 100%; }
    p { font-size: 14px; line-height: 20px; }
  }
</style>
