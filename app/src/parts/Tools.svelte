<!-- What the agent did between two texts. One sentence when it is done, line by line while it happens. -->
<script lang="ts">
  import { found } from "../lib/found.svelte";
  import type { ToolItem } from "../lib/types";
  import { outcome, sum, tally } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Picture from "./Picture.svelte";
  import ToolLine from "./ToolLine.svelte";

  let { items, live, leave, waited }: { items: ToolItem[]; live: boolean; leave: Map<number, string>; waited: [number, number][] } = $props();
  let opened = $state(false);
  const holds = $derived(items.some((i) => i.id === found.id));
  const open = $derived(opened || holds);
  function fold() {
    opened = !open;
    if (holds) found.id = 0;
  }
  const n = $derived(tally(items, leave));
  // While it works the last few steps show; the rest are a click away.
  const hidden = $derived(open ? 0 : live ? Math.max(0, items.length - 4) : items.length);
  /** The row tells what was done, not only how many steps are hidden. */
  const told = $derived(!live || open);
  const single = $derived(items.length === 1);
  const came = $derived(live || !items.length || single ? "" : outcome(items));
  const pictures = $derived(items.flatMap((i) => i.images ?? []));
</script>

<div class="tools">
  {#if !single && (hidden > 0 || open)}
    <button class="sum" onclick={fold} aria-expanded={open}>
      <span class={["turn", { open }]}><Icon name="chevron" size={14} /></span>
      <span class="text">{!told ? `${hidden} more ${hidden === 1 ? "step" : "steps"}` : sum(items)}</span>
      {#if came}<span class="came">· {came}</span>{/if}
      {#if told}
        {#if n.allowed}<span class="count">· you allowed {n.allowed}</span>{/if}
        {#if n.denied}<span class="count">· you denied {n.denied}</span>{/if}
        {#if n.waiting}<span class="count">· {n.waiting} waiting for you</span>{/if}
        {#if n.unfinished}<span class="count">· {n.unfinished} not finished</span>{/if}
        {#if n.unknown}<span class="count">· {n.unknown} {n.unknown === 1 ? "outcome" : "outcomes"} unknown</span>{/if}
        {#if n.running}<span class="count">· {n.running} running</span>{/if}
        {#if n.stopped}<span class="count">· {n.stopped} stopped</span>{/if}
        {#if n.failed}<span class="count bad">· {n.failed} failed</span>{/if}
      {/if}
    </button>
  {/if}
  <div class={{ inset: open && !single }}>
    {#each single ? items : items.slice(hidden) as item (item.id)}<ToolLine {item} leave={leave.get(item.id)} {waited} />{/each}
  </div>
  {#if pictures.length}<div class="pictures">{#each pictures as id (id)}<Picture {id} />{/each}</div>{/if}
</div>

<style>
  .sum { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 28px; color: var(--muted); font-size: 13px; }
  .sum:hover { color: var(--text-2); }
  .turn { display: grid; place-items: center; width: 16px; flex: none; transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .count { flex: none; font-size: 12px; }
  .bad { color: var(--red); }
  .came { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .pictures { display: flex; flex-wrap: wrap; gap: 8px; padding: 4px 0 4px 24px; }
  .inset { padding-left: 24px; }
</style>
