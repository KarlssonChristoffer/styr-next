<!-- Styr's own mark: nine dots that say how a thread stands. They pour while it works, form a question when it waits
     for the user, and rest when it does. -->
<script lang="ts">
  let { state }: { state: "working" | "you" | "failed" | "unread" | "rest" | "done" } = $props();
  const on: Record<string, number[]> = { you: [1, 4, 7], failed: [0, 2, 4, 6, 8], unread: [4], rest: [], done: [] };
</script>

<span class="mark {state}" aria-hidden="true">
  {#each { length: 9 } as _, i (i)}
    <i class={{ on: on[state]?.includes(i) }} style:--d="{((i % 3) + Math.floor(i / 3)) * 130}ms"></i>
  {/each}
</span>

<style>
  .mark { display: inline-grid; grid-template-columns: repeat(3, 3px); gap: 2px; flex: none; width: 13px; height: 13px; }
  i { width: 3px; height: 3px; border-radius: 1px; background: currentColor; opacity: 0.22; }
  i.on { opacity: 1; }
  .you { color: var(--amber); }
  .failed { color: var(--red); }
  .unread, .working { color: var(--accent); }
  .unread i.on { transform: scale(2); border-radius: 1px; }
  .rest, .done { color: var(--muted); }
  .working i { animation: pour 1.3s var(--d) infinite; }
  @keyframes pour {
    0%, 60%, 100% { opacity: 0.22; }
    25% { opacity: 1; }
  }
</style>
