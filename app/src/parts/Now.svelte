<!-- What the agent does this second, or left running when its turn was done, and the way to stop it. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { styr } from "../lib/styr.svelte";
  import { steps } from "../lib/steps";
  import type { Thread } from "../lib/types";
  import { doing, leftRunning, took } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Mark from "./Mark.svelte";

  let { thread }: { thread: Thread } = $props();
  let open = $state(false);
  const list = $derived(steps(styr.talks[thread.id]?.items ?? []));
  const left = $derived(list.filter((s) => s.state !== "completed").length);
  const at = $derived(list.find((s) => s.state === "in_progress"));
  let now = $state(Date.now());
  onMount(() => {
    const beat = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(beat);
  });
  const a = $derived(thread.activity);
  const asks = $derived(thread.state === "needs_you");
  /** The turn is done. Esc is for the agent, so it does not end these. */
  const between = $derived(!asks && thread.state !== "working");
  /** This takes the place of "Stop agent", so the second half of a double click must not count. */
  let was: boolean | undefined;
  let shown = -Infinity;
  $effect.pre(() => {
    if (between && was === false) shown = performance.now();
    was = between;
  });
  const stopBackground = () => performance.now() - shown > 600 && styr.stopBackground(thread.id);
  const said = $derived(asks ? { text: "Waiting for your reply", what: "", code: false } : a ? doing(a) : between ? { ...leftRunning(thread), code: false } : { text: "Working", what: "", code: false });
  const since = $derived(a ? now - a.since : 0);
</script>

{#if open && left && !between}
  <ol>
    {#each list as s, i (i)}
      <li class={s.state}><span>{#if s.state === "completed"}<Icon name="check" size={14} />{:else if s.state === "in_progress"}<Mark state="working" />{:else}<i></i>{/if}</span>{s.text}</li>
    {/each}
  </ol>
{/if}
<div class="now" role="status">
  {#if !asks}<Mark state="working" />{/if}
  <span class="text">{said.text} {#if said.what}<span class={{ code: said.code }}>{said.what}</span>{/if}</span>
  {#if since > 2000}<span class="time">{took(since)}</span>{/if}
  {#if a?.phase === "starting" && since > 15_000}<span class="time slow">Taking longer than usual</span>{/if}
  {#if left && !between}<button class="steps" onclick={() => (open = !open)} aria-expanded={open} title={at?.text ?? "Agent tasks"}>Step {Math.min(list.length - left + 1, list.length)} of {list.length}</button>{/if}
  {#if between}
    <button class="stop" onclick={stopBackground} disabled={a?.phase === "stopping"} aria-label="Stop background work" title="Stop what runs in the background">Stop</button>
  {:else}
    <button class="stop" onclick={() => styr.stop(thread.id)} disabled={a?.phase === "stopping"} aria-label="Stop agent" title="Stop agent (Esc)">Stop<span>{" "}agent <kbd>Esc</kbd></span></button>
  {/if}
</div>

<style>
  .now { display: flex; align-items: center; gap: 8px; height: 40px; padding: 0 4px; color: var(--text-2); font-size: 13px; }
  .text { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .code { font-family: var(--mono); font-size: 12px; }
  .time { flex: none; color: var(--muted); font-variant-numeric: tabular-nums; }
  ol { margin: 0; padding: 12px 16px 8px; list-style: none; max-height: min(240px, 24vh); overflow-y: auto; }
  li { overflow-wrap: anywhere; display: flex; gap: 12px; padding: 4px 0; font-size: 13px; color: var(--muted); }
  li span { display: grid; place-items: center; width: 13px; height: 20px; flex: none; }
  li i { width: 5px; height: 5px; border-radius: 50%; border: 1px solid currentColor; }
  .in_progress { color: var(--text); }
  .stop { margin-left: auto; margin-right: -8px; }
  .steps + .stop { margin-left: 0; }
  .steps { margin-left: auto; font-variant-numeric: tabular-nums; }
  button { flex: none; height: 32px; padding: 0 12px; border-radius: var(--r-m); color: var(--muted); font-weight: 500; }
  button:hover:not(:disabled) { background: var(--hover); color: var(--text); }
  kbd { margin-left: 4px; font-size: 11px; opacity: 0.7; }
  @media (max-width: 480px) {
    .stop span { display: none; }
    .now { gap: 6px; font-size: 12px; }
    .now:has(.slow) { height: auto; min-height: 32px; flex-wrap: wrap; row-gap: 0; }
    .slow { order: 1; width: 100%; }
  }
  @media (max-height: 640px), (max-width: 480px) {
    .now { height: 32px; padding: 0; }
    button { padding: 0 4px; }
    .stop { margin-right: -4px; }
  }
</style>
