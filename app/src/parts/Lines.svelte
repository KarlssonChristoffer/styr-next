<!-- Lines that were added and taken away. The sign says it too, not only the colour. -->
<script lang="ts">
  import type { Line } from "../lib/diff";

  let { lines }: { lines: Line[] } = $props();
  const looks = { "+": "plus", "-": "minus", " ": "", "@": "about" };
</script>

<pre>{#each lines as l, i (i)}<span class={looks[l.sign]}>{l.sign === "@" ? l.text : `${l.sign} ${l.text}`}{"\n"}</span>{/each}</pre>

<style>
  pre { margin: 0; padding: 8px 12px; max-height: var(--lines-height, 360px); overflow: auto; font-size: 13px; line-height: 20px; color: var(--text-2); white-space: pre-wrap; overflow-wrap: anywhere; }
  .plus, .minus, .about { display: block; margin: 0 -12px; padding: 0 12px; }
  .plus { background: var(--green-bg); color: var(--green); }
  .minus { background: var(--red-bg); color: var(--red); }
  .about { color: var(--muted); font-size: 12px; }
  .about:not(:first-child) { margin-top: 8px; }
</style>
