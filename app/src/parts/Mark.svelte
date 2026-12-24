<!-- Styr's own mark: nine dots show the state even with motion disabled. -->
<script lang="ts">
  let { state }: { state: "brand" | "working" | "you" | "failed" | "unread" | "rest" | "done" } = $props();
  const on: Record<string, number[]> = { brand: [0, 1, 2, 3, 4, 5, 6, 7, 8], working: [0, 3, 4, 6, 8], you: [1, 4, 7], failed: [0, 2, 4, 6, 8], unread: [4], rest: [], done: [] };
</script>

<span class="mark {state}" aria-hidden="true">
  {#each { length: 9 } as _, i (i)}
    <i class={{ on: on[state]?.includes(i) }}></i>
  {/each}
</span>

<style>
  .mark { display: inline-grid; grid-template-columns: repeat(3, 3px); gap: 2px; flex: none; width: 13px; height: 13px; }
  i { width: 3px; height: 3px; border-radius: 1px; background: currentColor; opacity: 0.22; }
  i.on { opacity: 1; }
  .brand { color: var(--accent); transform: scale(1.45); margin: 0 4px; }
  .brand i:nth-child(3), .brand i:nth-child(7) { opacity: .24; }
  .brand i:nth-child(4), .brand i:nth-child(6) { border-radius: 50%; }
  .you { color: var(--amber); }
  .failed { color: var(--red); }
  .unread, .working { color: var(--accent); }
  .unread i.on { transform: scale(2); border-radius: 1px; }
  .rest, .done { color: var(--muted); }
  .working i.on { border-radius: 50%; }
</style>
