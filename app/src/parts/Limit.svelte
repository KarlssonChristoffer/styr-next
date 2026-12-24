<!-- A thread that the usage limit stopped: when it opens, and whether Styr goes on by itself then. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { stopped } from "../lib/limit";
  import { styr } from "../lib/styr.svelte";
  import type { Limit, Thread } from "../lib/types";
  import { GO_ON } from "../lib/words";

  let { thread, limit }: { thread: Thread; limit: Limit } = $props();
  let now = $state(Date.now());
  onMount(() => {
    const beat = setInterval(() => (now = Date.now()), 5000);
    return () => clearInterval(beat);
  });
  const { text, can } = $derived(stopped(limit, now));
  let busy = false;
  async function act(e: MouseEvent) {
    // The button means the opposite as soon as it is pressed, so the rest of a double click must not press it again.
    if (busy || e.detail > 1) return;
    busy = true;
    if (can === "again") styr.send(thread.id, GO_ON, []);
    else await styr.waitForLimit(thread.id, can === "wait", limit.at);
    busy = false;
  }
</script>

<div class="limit">
  <p role="status">{text}</p>
  <!-- One button for all of it, so the keyboard stays on it. -->
  {#if can}<button class="btn quiet" onclick={act} onkeydown={(e) => e.repeat && e.key === "Enter" && e.preventDefault()}>{can === "wait" ? "Continue when it opens" : can === "cancel" ? "Stop waiting" : "Try again"}</button>{/if}
</div>

<style>
  .limit { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 0 12px; padding: 4px; color: var(--text-2); font-size: 13px; }
  p { flex: 1 1 240px; min-width: 0; padding: 4px 0; overflow-wrap: anywhere; }
  .limit button { flex: none; margin: 0 -8px 0 auto; color: var(--accent); font-size: 13px; }
</style>
