<!-- The agent's text. Drawn block by block, so only the last one changes while it writes. -->
<script lang="ts">
  import { links } from "../lib/files.svelte";
  import { blocks, html, settled } from "../lib/markdown";
  import { openUrl } from "../lib/native";

  let { text, done = true, exact = false }: { text: string; done?: boolean; /** Leaves nothing out, for a text the user says yes to. */ exact?: boolean } = $props();
  // A replacement item can carry the same text and state. These stop an unchanged reply from being drawn again.
  const said = $derived(text);
  const ended = $derived(done);
  const parts = $derived(blocks(said, exact));

  async function click(e: MouseEvent) {
    const el = e.target as HTMLElement;
    const link = el.closest("a");
    if (link) {
      e.preventDefault();
      void openUrl(link.href);
    }
    const pre = el.closest("pre");
    // The copy button is the block's top right corner, drawn in CSS.
    if (pre && el === pre) {
      const r = pre.getBoundingClientRect();
      if (e.clientY - r.top > 40 || r.right - e.clientX > 88) return;
      await navigator.clipboard.writeText(pre.querySelector("code")?.textContent ?? "");
      pre.dataset.copied = "";
      setTimeout(() => delete pre.dataset.copied, 1400);
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
<div data-find class={["reply", { writing: !done }]} onclick={click} {@attach ended && links(said)}>
  {#each parts as part, i (i)}
    <!-- Derived values, so that a new word makes safe HTML of its own block only and not of all before it. -->
    {const whole = $derived(ended || i < parts.length - 1)}
    {const source = $derived(whole ? part : settled(part))}
    <!-- eslint-disable-next-line svelte/no-at-html-tags -- html() has made it safe -->
    <div class="block">{@html html(source, whole, exact)}</div>
  {/each}
</div>

<style>
  .reply { font-size: clamp(16px, 1.15vw, 18px); line-height: 1.6; color: inherit; overflow-wrap: anywhere; }
  .block + .block { margin-top: 12px; }
  .reply :global(:is(h1, h2, h3, h4)) { font-size: 1em; line-height: 1.4; font-weight: 600; margin: 1.25em 0 0; }
  .reply :global(h1) { font-size: 1.25em; }
  .reply :global(h2) { font-size: 1.12em; }
  .block:first-child :global(:is(h1, h2, h3, h4)) { margin-top: 0; }
  .reply :global(p + p), .reply :global(li > p + *) { margin-top: 12px; }
  .reply :global(:is(ul, ol)) { padding-left: 24px; }
  .reply :global(li + li) { margin-top: 4px; }
  .reply :global(li::marker) { color: var(--muted); }
  .reply :global(a) { color: var(--accent); text-underline-offset: 3px; text-decoration-color: color-mix(in srgb, var(--accent) 40%, transparent); }
  .reply :global(a) { unicode-bidi: isolate; }
  /* Where a link leads, when its text says something else, and for whoever comes to it with the keyboard. */
  .reply :global(a[data-to])::after, .reply :global(a:focus-visible:not([data-to]))::after { content: " (" attr(data-to) ")"; unicode-bidi: isolate; color: var(--muted); font-size: 0.87em; }
  .reply :global(a:focus-visible:not([data-to]))::after { content: " (" attr(title) ")"; }
  .reply :global(a:not([href], .named)) { color: inherit; text-decoration: none; }
  .reply :global(.named) { color: var(--accent); cursor: pointer; text-decoration: underline; text-underline-offset: 3px; text-decoration-color: color-mix(in srgb, var(--accent) 40%, transparent); }
  .reply :global(:is(a, .named):hover) { text-decoration-color: currentcolor; }
  .reply :global(.named code) { color: inherit; }
  .reply :global(strong) { font-weight: 600; }
  .reply :global(:not(pre) > code) { padding: 1px 4px; border-radius: 4px; background: var(--surface); }
  .reply :global(pre) { position: relative; margin: 0; padding: 12px 16px; border-radius: var(--r-m); background: var(--side); font-size: max(13px, 0.86em); line-height: 1.55; overflow-x: auto; }
  .reply :global(pre code) { font-size: inherit; }
  .reply :global(pre::after) { content: "Copy"; position: absolute; top: 8px; right: 8px; padding: 2px 8px; border-radius: var(--r-s); background: var(--raised); color: var(--muted); font: 500 12px/20px var(--font); opacity: 0; cursor: pointer; transition: opacity 120ms; }
  .reply :global(pre:hover::after) { opacity: 1; }
  .reply :global(pre[data-copied]::after) { content: "Copied"; color: var(--green); }
  .reply :global(blockquote) { margin: 0; padding-left: 16px; border-left: 2px solid var(--line-strong); color: var(--text-2); }
  .reply :global(hr) { border: 0; border-top: 1px solid var(--line); }
  .block:has(> :global(table)) { overflow-x: auto; }
  .reply :global(table) { border-collapse: collapse; font-size: 0.94em; width: 100%; }
  .reply :global(:is(th, td)) { padding: 10px 20px 10px 0; border-bottom: 1px solid var(--line); text-align: left; vertical-align: top; }
  .reply :global(th) { font-weight: 600; border-bottom-color: var(--line-strong); }
  .writing .block:last-child :global(> :last-child:not(pre, table, ul, ol))::after { content: ""; display: inline-block; width: 7px; height: 15px; margin-left: 3px; vertical-align: -2px; border-radius: 1px; background: var(--accent); }
  .reply :global(.hljs-comment), .reply :global(.hljs-quote) { color: var(--muted); }
  .reply :global(:is(.hljs-keyword, .hljs-selector-tag, .hljs-built_in, .hljs-type)) { color: #b7a7e8; }
  .reply :global(:is(.hljs-string, .hljs-attr, .hljs-addition)) { color: #a9c79a; }
  .reply :global(:is(.hljs-number, .hljs-literal, .hljs-symbol)) { color: #dfb57c; }
  .reply :global(:is(.hljs-title, .hljs-name, .hljs-section)) { color: #9dbbe8; }
  .reply :global(.hljs-deletion) { color: var(--red); }
  @media (max-height: 640px) {
    .reply { font-size: 14px; line-height: 20px; }
  }
</style>
