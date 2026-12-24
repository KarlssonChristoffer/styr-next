<!-- One thing the agent did. Opens to show the command and its output, or what changed in the file. -->
<script lang="ts">
  import { changes } from "../lib/diff";
  import type { ToolItem } from "../lib/types";
  import { styr } from "../lib/styr.svelte";
  import { inside, lasted, result, silent, tool, UNCLEAR, verb } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Mark from "./Mark.svelte";

  let { item, leave, waited }: { item: ToolItem; leave?: string; waited: [number, number][] } = $props();
  let open = $state(false);
  const said = $derived(tool(item.name, item.input));
  const came = $derived(result(item));
  const path = (p: string) => inside(p, styr.thread?.cwd ?? "");
  const running = $derived(item.status === "running" && !item.outcome_unknown);
  const no = $derived(leave === "you denied");
  const asks = $derived(leave === "waiting for you" && running);
  /** A question may hold it up, so nothing here says that it runs. */
  const unclear = $derived(leave === UNCLEAR && running);
  const lines = $derived(changes(item.name, item.input));
  const plus = $derived(lines?.filter((l) => l.sign === "+").length ?? 0);
  const minus = $derived(lines?.filter((l) => l.sign === "-").length ?? 0);
  const inner = $derived(item.inside ? tool(item.inside.name, item.inside.input) : null);
  /** What it was asked for, without the names of fields. */
  const asked = $derived.by(() => {
    const i = item.input ?? {};
    const known = [path(i.file_path ?? i.notebook_path ?? ""), i.pattern && `Searched for: ${i.pattern}`, i.path && `Path: ${i.path}`, i.query, i.url, i.prompt, i.skill].filter(Boolean);
    return known.length ? known.join("\n") : Object.values(i).map((v) => (typeof v === "string" ? v : JSON.stringify(v))).join("\n");
  });
  // Claude Code writes a line of its own when it is stopped; the row says it already.
  const output = $derived(item.status === "stopped" && item.output.length < 200 ? "" : item.output);
  const time = $derived(lasted(item, waited));
</script>

<div class="tool">
  <button class="line" onclick={() => (open = !open)} aria-expanded={open}>
    <span class={["sign", !no && !item.outcome_unknown && item.status]}>
      {#if asks}<Mark state="you" />{:else if running && !no && !unclear}<Mark state="working" />{:else if item.status === "failed" && !no}<Icon name="x" size={14} />{:else}<span class={["turn", { open }]}><Icon name="chevron" size={14} /></span>{/if}
    </span>
    <span class="said">{verb(item, leave)} {#if said.what}<span class={{ code: said.code }}>{said.what}</span>{/if}</span>
    {#if lines}<span class="count"><b>+{plus}</b> <s>−{minus}</s></span>{/if}
    {#if item.outcome_unknown}
      <span>· outcome unknown</span>
      {#if leave && leave !== UNCLEAR}<span>· {leave}</span>{/if}
    {:else if no || asks}<span>· {leave}</span>
    {:else}
      {#if item.status === "failed"}<span class="bad">· failed</span>{:else if item.status === "stopped"}<span>· stopped</span>{:else if item.status === "ok" && !said.done && said.group === "run" && !came}<span>· done</span>{/if}
      {#if leave}<span>· {leave}</span>{/if}
    {/if}
    {#if came}<span class="result">· {came}</span>{/if}
    {#if time}<span>· {time}</span>{/if}
  </button>
  {#if inner && running}<p class="inner">{inner.now} <span class={{ code: inner.code }}>{inner.what}</span>{#if item.steps > 1}<span> · {item.steps} steps</span>{/if}</p>{/if}
  {#if open}
    <div class="more">
      {#if lines}
        <p class="path">{path(item.input.file_path)}</p>
        <pre>{#each lines as l, i (i)}<span class={l.sign === "+" ? "plus" : l.sign === "-" ? "minus" : ""}>{l.sign} {l.text}{"\n"}</span>{/each}</pre>
        {#if item.status === "failed"}<pre class="bad">{item.output}</pre>{/if}
      {:else}
        {#if item.input?.command}<pre class="command">{item.input.command}</pre>
        {:else if asked}<pre class="command">{asked}</pre>{/if}
        {#if output}<pre class={{ bad: item.status === "failed" }}>{output}</pre>{:else if !running}<p class="path">{silent(item, leave)}</p>{/if}
      {/if}
    </div>
  {/if}
</div>

<style>
  .line { display: flex; align-items: center; gap: 6px; width: 100%; min-height: 28px; padding: 4px 8px 4px 0; border-radius: var(--r-s); color: var(--muted); font-size: 13px; }
  .line:hover, .line[aria-expanded=true] { color: var(--text-2); }
  .sign { display: grid; place-items: center; width: 16px; flex: none; }
  .sign.failed, .bad { color: var(--red); }
  .turn { transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .said { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .code { font-family: var(--mono); font-size: 12px; color: var(--text-2); }
  .line > span:not(.said, .sign) { flex: none; font-size: 12px; font-variant-numeric: tabular-nums; }
  .line > .result { flex: 0 1 auto; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .count b { font-weight: 400; color: var(--green); }
  .count s { text-decoration: none; color: var(--red); }
  .inner { padding: 0 0 4px 24px; font-size: 12px; line-height: 16px; color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .more { margin: 4px 0 8px 24px; border-radius: var(--r-m); background: var(--side); overflow: hidden; }
  .path { padding: 8px 12px; font-size: 12px; line-height: 16px; color: var(--muted); overflow-wrap: anywhere; }
  pre { margin: 0; padding: 8px 12px; max-height: 360px; overflow: auto; font-size: 13px; line-height: 20px; color: var(--text-2); white-space: pre-wrap; overflow-wrap: anywhere; }
  .command { color: var(--text); }
  .command + pre { border-top: 1px solid var(--line); }
  .plus, .minus { display: block; margin: 0 -12px; padding: 0 12px; }
  .plus { background: var(--green-bg); color: var(--green); }
  .minus { background: var(--red-bg); color: var(--red); }
</style>
