<!-- Opens the file a step read or wrote. Not there until the server has said that the file is. -->
<script lang="ts">
  import { files } from "../lib/files.svelte";
  import { styr } from "../lib/styr.svelte";
  import { base } from "../lib/words";

  let { name, since }: { name: string; since: number } = $props();
  const thread = styr.current!;
  let there = $state(false);
  const watch = (el: HTMLElement) => files.near(el, async () => (there = (await files.exist(thread, [name])).has(name)));
</script>

<span {@attach watch}>{#if there}<button onclick={() => files.open(thread, { name }, since)} aria-haspopup="dialog" aria-label="Open {base(name)}">Open</button>{/if}</span>

<style>
  span { flex: none; min-width: 1px; min-height: 1px; }
  button { padding: 2px 8px; border-radius: var(--r-s); color: var(--accent); font-size: 12px; line-height: 16px; }
  button:hover { background: var(--hover); }
</style>
