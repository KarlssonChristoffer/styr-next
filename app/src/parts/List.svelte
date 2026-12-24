<!-- All threads, by whose turn it is. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { drafts } from "../lib/drafts.svelte";
  import { styr } from "../lib/styr.svelte";
  import type { Thread } from "../lib/types";
  import { base, byNeed, limit, shelf, status, when } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Mark from "./Mark.svelte";

  let done = $state(false);
  let query = $state("");
  let now = $state(Date.now());
  onMount(() => {
    const beat = setInterval(() => (now = Date.now()), 30_000);
    return () => clearInterval(beat);
  });

  let field: HTMLInputElement;
  let at = $state(0);
  /** Threads where the words were said, and the line they are on. */
  let lines = $state<Record<string, string>>({});
  $effect(() => {
    const q = query.trim();
    at = 0;
    if (q.length < 2) {
      lines = {};
      return;
    }
    const timer = setTimeout(async () => {
      const said = await styr.search(q);
      if (q === query.trim()) lines = said;
    }, 120);
    return () => clearTimeout(timer);
  });
  const named = (t: Thread) => `${t.title} ${t.cwd} ${t.branch ?? ""}`.toLowerCase().includes(query.trim().toLowerCase());
  const found = $derived(styr.list.filter((t) => named(t) || lines[t.id]));
  const on = (t: Thread) => (t.id === styr.held && shelf(t) === "rest" ? "you" : shelf(t));
  const groups = $derived([
    { id: "you", name: "Väntar på dig", threads: found.filter((t) => on(t) === "you").sort(byNeed) },
    { id: "working", name: "Arbetar", threads: found.filter((t) => on(t) === "working") },
    { id: "rest", name: "Tidigare", threads: found.filter((t) => on(t) === "rest") },
    { id: "done", name: "Avslutade", threads: found.filter((t) => on(t) === "done") },
  ]);
  /** Names more than one thread has. Those also show when they began. */
  const twins = $derived.by(() => {
    const seen = new Set<string>();
    return new Set(styr.list.filter((t) => !t.archived).map((t) => t.title).filter((n) => seen.has(n) || !seen.add(n)));
  });
  const flat = $derived(groups.flatMap((g) => g.threads));
  export function find() {
    field.focus();
    field.select();
  }
  const leave = () => document.querySelector<HTMLElement>("main textarea")?.focus();
  function go(t: Thread) {
    styr.seek = lines[t.id] ? query.trim().toLowerCase() : "";
    styr.open(t.id);
  }
  function key(e: KeyboardEvent) {
    if (e.key === "Escape") {
      query = "";
      leave();
    } else if (e.key === "ArrowDown") at = Math.min(at + 1, flat.length - 1);
    else if (e.key === "ArrowUp") at = Math.max(at - 1, 0);
    else if (e.key === "Enter" && query && flat[at]) {
      go(flat[at]);
      query = "";
      leave();
    } else return;
    e.preventDefault();
    e.stopPropagation();
  }
  const into = (el: HTMLElement) => el.scrollIntoView({ block: "nearest" });
  /** A thread the user has read stays where it was until they leave it, but no longer counts. */
  const read = (t: Thread) => t.id === styr.held && shelf(t) === "rest";
  const mark = (t: Thread) => (t.archived ? "done" : t.state === "needs_you" ? "you" : t.state === "failed" ? "failed" : t.state === "working" ? "working" : t.unsent ? "you" : t.unread || t.question ? "unread" : "rest");
</script>

<nav aria-label="Trådar">
  <button class={["new", { here: !styr.current }]} onclick={() => styr.open(null)} title="Ny tråd (Ctrl+N)"><Icon name="plus" />Ny tråd</button>
  <label class="search" title="Sök i namn och innehåll (Ctrl+K)"><Icon name="search" /><input bind:this={field} bind:value={query} placeholder="Sök" aria-label="Sök bland trådar" onkeydown={key} /></label>
  <div class="scroll">
    {#each groups as g (g.id)}
      {#if g.threads.length}
        {#if g.id === "done"}
          <button class="head" onclick={() => (done = !done)} aria-expanded={done || !!query}><span class={["turn", { open: done || !!query }]}><Icon name="chevron" size={12} /></span>{g.name} <i>{g.threads.length}</i></button>
        {:else}{const n = $derived(g.threads.filter((t) => !read(t)).length)}<h2 class={["head", { you: g.id === "you" }]} title={g.id === "you" ? "Ctrl+J går till nästa" : undefined}>{g.name} {#if n}<i>{n}</i>{/if}{#if g.id === "you" && n > 1}<kbd>Ctrl J</kbd>{/if}</h2>{/if}
        {#if g.id !== "done" || done || query}
          {#each g.threads as t (t.id)}
            <button class={["thread", { here: t.id === styr.current, strong: g.id === "you" && !read(t), at: !!query && flat[at] === t }]} {@attach (query ? flat[at] === t : t.id === styr.current) && into} aria-current={t.id === styr.current} onclick={() => go(t)} title={t.cwd}>
              <Mark state={mark(t)} />
              <span class="title">{t.title}{#if twins.has(t.title)}<i>{when(t.created, now)}</i>{/if}</span>
              <span class="meta">{#if lines[t.id] && !named(t)}<span>{lines[t.id]}</span>{:else}<span class="where">{base(t.cwd)}</span>{#if status(t)}<span class={[mark(t), { ask: !t.archived && t.state === "idle" && !!t.question }]} title={status(t)}>{status(t)}</span>{/if}{#if drafts[t.id] && t.state !== "needs_you"}<span class="draft">Utkast</span>{/if}{/if}<time>{when(t.updated, now)}</time></span>
            </button>
          {/each}
        {/if}
      {/if}
    {/each}
    {#if query && !found.length}<p>Inga träffar</p>{/if}
  </div>
  {#if styr.toast}
    <div class="toast" role="status"><span>{styr.toast.text}</span>{#if styr.toast.undo}<button onclick={() => (styr.toast?.undo?.(), (styr.toast = null))}>Ångra</button>{/if}</div>
  {/if}
  {#if limit(styr.limit, now)}<p class="limit">{limit(styr.limit, now)}</p>{/if}
</nav>

<style>
  @media (max-width: 960px) { nav { width: 232px !important; } }
  nav { display: flex; flex-direction: column; width: 304px; flex: none; padding: 12px 8px 0; background: var(--side); }
  .new { display: flex; align-items: center; gap: 12px; height: 36px; padding: 0 12px; border-radius: var(--r-m); font-weight: 500; }
  .new:hover, .thread:hover { background: rgb(236 232 226 / 5%); }
  .new.here, .thread.here, .thread.at { background: rgb(236 232 226 / 9%); }
  .search { display: flex; align-items: center; gap: 12px; height: 36px; padding: 0 12px; color: var(--muted); }
  .search input { flex: 1; min-width: 0; background: none; border: 0; color: var(--text); }
  .search input::placeholder { color: var(--muted); }
  .scroll { flex: 1; min-height: 0; overflow-y: auto; padding-bottom: 16px; }
  .head { display: flex; align-items: center; gap: 6px; padding: 20px 12px 6px; font-size: 12px; line-height: 16px; font-weight: 500; color: var(--muted); }
  .head.you { color: var(--text); }
  .head i { font-style: normal; font-weight: 400; color: var(--muted); }
  .head kbd { margin-left: auto; font-size: 11px; font-weight: 400; color: var(--muted); }
  .turn { transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .title i { margin-left: 8px; font-style: normal; font-weight: 400; font-size: 12px; color: var(--muted); }
  .thread { scroll-margin-top: 48px; display: grid; grid-template-columns: 13px minmax(0, 1fr); column-gap: 12px; align-items: center; width: 100%; padding: 8px 12px; border-radius: var(--r-m); }
  .thread:focus-visible { outline-offset: -2px; }
  .title { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); }
  .strong .title, .here .title { color: var(--text); }
  .strong .title { font-weight: 500; }
  .meta { grid-column: 2; display: flex; gap: 8px; font-size: 13px; line-height: 16px; color: var(--muted); white-space: nowrap; }
  .meta > span { overflow: hidden; text-overflow: ellipsis; }
  .meta .where { flex: none; max-width: 45%; }
  .meta .you { color: var(--amber); }
  .meta .ask { color: var(--text-2); }
  .meta .failed { color: var(--red); flex: none; }
  .draft { flex: none; color: var(--text-2); }
  time { margin-left: auto; flex: none; font-variant-numeric: tabular-nums; }
  .toast { display: flex; align-items: baseline; gap: 12px; margin: 8px 0 12px; padding: 10px 12px; border-radius: var(--r-m); background: var(--raised); border: 1px solid var(--line-strong); }
  .toast span { flex: 1; overflow-wrap: anywhere; }
  .toast button { color: var(--accent); font-weight: 500; }
  .limit { border-top: 1px solid var(--line); font-size: 12px; line-height: 16px; }
  p { padding: 12px; color: var(--muted); }
</style>
