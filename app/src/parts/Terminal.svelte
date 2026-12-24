<!-- How to go on with a thread in a terminal. Styr gives the command and never runs it. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { Rejected, styr } from "../lib/styr.svelte";

  let { thread, onclose }: { thread: string; onclose: () => void } = $props();

  let commands = $state<{ shell: string; command: string }[]>([]);
  let problem = $state("");
  let said = $state("");
  let unchecked = $state(false);
  let old = false;
  // Asked for once, as it opens, and not again each time the thread changes: the server lets go of the conversation then.
  onMount(() => {
    void ask();
    return () => (old = true);
  });

  async function ask(closed = false) {
    problem = "";
    try {
      const t = await styr.terminal(thread, closed);
      if (!old) commands = t.commands;
    } catch (e) {
      if (old) return;
      problem = (e as Error).message;
      unchecked = e instanceof Rejected && e.unchecked === "agent";
    }
  }

  async function copy({ shell, command }: { shell: string; command: string }) {
    try {
      await navigator.clipboard.writeText(command);
      said = `Copied for ${shell}.`;
    } catch {
      said = "Could not copy. Select the command and copy it yourself.";
    }
  }
  const focus = (el: HTMLElement) => el.focus();
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section aria-label="Continue in a terminal" onkeydown={(e) => e.key === "Escape" && (e.preventDefault(), e.stopPropagation(), onclose())}>
  {#if problem}
    <p role="alert">{problem}</p>
    {#if unchecked}
      <div class="command">
        <button class="btn" onclick={() => ask()} {@attach focus}>Try again</button>
        <button class="btn quiet" onclick={() => ask(true)}>It has ended, show the command</button>
      </div>
    {/if}
  {:else if !commands.length}
    <p role="status">Waiting for the agent here to end…</p>
  {:else}
    <p>Run one of these in your terminal. Use the conversation in one place at a time: messages can go missing if both work in it. Close it in the terminal before you write here again. The agent will then have what was said there, but Styr will not show it.</p>
    {#each commands as c, i (c.shell)}
      <div class="command">
        <code>{c.command}</code>
        <button class="btn" onclick={() => copy(c)} {@attach i === 0 && focus}>Copy for {c.shell}</button>
      </div>
    {/each}
  {/if}
  <div class="end">
    <span role="status">{said}</span>
    <button class="btn quiet" onclick={onclose}>Close</button>
  </div>
</section>

<style>
  section { flex: none; width: min(var(--column), 100% - 48px); max-height: 50vh; overflow-y: auto; margin: 12px auto 0; padding: 12px 16px; border: 1px solid var(--line-strong); border-radius: var(--r-l); }
  p { color: var(--text-2); }
  .command { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 12px; }
  code { flex: 1 1 260px; min-width: 0; padding: 6px 10px; border-radius: var(--r-m); background: var(--surface); overflow-wrap: anywhere; user-select: text; }
  .end { display: flex; align-items: center; justify-content: space-between; gap: 8px; margin-top: 8px; color: var(--text-2); font-size: 13px; }
  .end .btn { margin-right: -12px; }
  @media (max-height: 640px) { section { width: calc(100% - 32px); margin-top: 8px; } }
</style>
