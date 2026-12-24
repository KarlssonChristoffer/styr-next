<!-- Conversations from a terminal in the chosen folder, to go on with one of them. Nothing is shown when there are none. -->
<script lang="ts">
  import { styr } from "../lib/styr.svelte";
  import type { Conversation } from "../lib/types";
  import { ago } from "../lib/words";
  import Pick from "./Pick.svelte";

  let { folder, value, onpick }: { folder: string; value: string | null; onpick: (c: Conversation) => void } = $props();

  let found = $state<{ conversations: Conversation[]; more: boolean }>({ conversations: [], more: false });
  $effect(() => {
    found = { conversations: [], more: false };
    if (styr.link !== "on") return;
    let old = false;
    void styr.earlier(folder).then((f) => old || (found = f));
    return () => (old = true);
  });
  const about = (c: Conversation) => {
    const title = c.thread && styr.threads[c.thread]?.title;
    return title ? `Already in Styr. Opens “${title}”` : `Last used ${ago(c.updated)}`;
  };
  const options = $derived(found.conversations.map((c) => ({ value: c.id as string | null, name: c.words ?? "Conversation without readable text", about: about(c) })));

  function pick(id: string | null) {
    const c = found.conversations.find((c) => c.id === id);
    if (!c) return;
    if (c.thread && styr.threads[c.thread]) styr.open(c.thread);
    else onpick(c);
  }
</script>

{#if options.length}
  <div class="earlier">
    <Pick label="Continue a conversation from the terminal" {value} {options} onpick={pick} search={options.length > 8}>
      {#snippet button()}<span>Continue a conversation from the terminal</span>{/snippet}
    </Pick>
    {#if found.more}<small>The latest {options.length} are listed.</small>{/if}
  </div>
{/if}

<style>
  .earlier { display: flex; flex-wrap: wrap; align-items: center; gap: 0 8px; margin-top: 4px; padding: 0 8px; font-size: 13px; }
  .earlier :global(.trigger) { color: var(--accent); }
  small { padding: 0 8px; color: var(--muted); }
</style>
