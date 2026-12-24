<!-- What the agent asked and what the user said, left in the thread to look back at. -->
<script lang="ts">
  import type { AskItem } from "../lib/types";
  import { found } from "../lib/found.svelte";
  import { answered } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Reply from "./Reply.svelte";

  let { ask, alone }: { ask: AskItem; alone?: boolean } = $props();
  let opened = $state(false);
  const open = $derived(opened || found.id === ask.id);
  const long = $derived(String(ask.input.plan ?? "").split("\n").length > 10);
  function fold() {
    opened = !open;
    if (found.id === ask.id) found.id = 0;
  }
  const questions = $derived<{ question: string }[]>(ask.input.questions ?? []);
</script>

{#if ask.what === "question"}
  <div class="card">
    {#each questions as q (q.question)}
      <p data-find>{q.question}</p>
      {#if ask.answer?.answers?.[q.question]}
        <p class="said" data-find><span>{ask.status === "gone" ? "Your answer" : "You replied"}</span> {ask.answer.answers[q.question]}</p>
      {/if}
    {/each}
    {#if answered(ask)}<p class="said" data-find><span>{answered(ask)}</span></p>{/if}
  </div>
{:else if ask.what === "plan"}
  <div class="card">
    {#if long}<button onclick={fold} aria-expanded={open}><span class={["turn", { open }]}><Icon name="chevron" size={14} /></span>Agent’s plan</button>{/if}
    <div class={["plan", { open: open || !long }]}><Reply text={ask.input.plan ?? ""} /></div>
    <p class="said" data-find><span>{answered(ask)}</span></p>
  </div>
{:else}
  <p class="note" data-find>{answered(ask, alone)}</p>
{/if}

<style>
  .card { padding-left: 14px; border-left: 2px solid var(--line-strong); }
  .card p { overflow-wrap: anywhere; }
  .said { margin-top: 4px; }
  .said + p { margin-top: 12px; }
  .said span, .note { color: var(--muted); font-size: 13px; }
  button { display: flex; align-items: center; gap: 8px; font-weight: 500; }
  .turn { display: grid; color: var(--muted); transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .plan { margin: 8px 0; max-height: 200px; overflow: hidden; mask-image: linear-gradient(#000 60%, transparent); }
  .plan.open { max-height: none; mask-image: none; }
</style>
