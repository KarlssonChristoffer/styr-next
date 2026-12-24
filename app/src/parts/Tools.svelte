<!-- What the agent did between two texts. One sentence when it is done, line by line while it happens. -->
<script lang="ts">
  import type { ToolItem } from "../lib/types";
  import { outcome, sum } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Picture from "./Picture.svelte";
  import ToolLine from "./ToolLine.svelte";

  let { items, live, leave }: { items: ToolItem[]; live: boolean; leave: Map<string, string> } = $props();
  let open = $state(false);
  const failed = $derived(items.filter((i) => i.status === "failed" && leave.get(i.tool_id) !== "you denied").length);
  // While it works the last few steps show; the rest are a click away.
  const hidden = $derived(open ? 0 : live ? Math.max(0, items.length - 4) : items.length);
  const allowed = $derived(items.filter((i) => leave.get(i.tool_id)?.startsWith("you allowed")).length);
  const single = $derived(items.length === 1);
  const came = $derived(live || !items.length || single ? "" : outcome(items));
  const pictures = $derived(items.flatMap((i) => i.images ?? []));
</script>

<div class="tools">
  {#if !single && (hidden > 0 || open)}
    <button class="sum" onclick={() => (open = !open)} aria-expanded={open}>
      <span class={["turn", { open }]}><Icon name="chevron" size={14} /></span>
      <span class="text">{live && !open ? `${hidden} more ${hidden === 1 ? "step" : "steps"}` : sum(items)}</span>
      {#if came}<span class="came">· {came}</span>{/if}
      {#if allowed && !live}<span class="yes">· you allowed {allowed}</span>{/if}
      {#if failed && !live}<span class="bad">· {failed} failed</span>{/if}
    </button>
  {/if}
  <div class={{ inset: open && !single }}>
    {#each single ? items : items.slice(hidden) as item (item.id)}<ToolLine {item} leave={leave.get(item.tool_id)} />{/each}
  </div>
  {#if pictures.length}<div class="pictures">{#each pictures as id (id)}<Picture {id} />{/each}</div>{/if}
</div>

<style>
  .sum { display: flex; align-items: center; gap: 8px; width: 100%; min-height: 28px; color: var(--muted); font-size: 13px; }
  .sum:hover { color: var(--text-2); }
  .turn { display: grid; place-items: center; width: 16px; flex: none; transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bad { font-size: 12px; color: var(--red); }
  .came { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .yes { font-size: 12px; }
  .pictures { display: flex; flex-wrap: wrap; gap: 8px; padding: 4px 0 4px 24px; }
  .inset { padding-left: 24px; }
</style>
