<!-- All threads, by whose turn it is. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { drafts } from "../lib/drafts.svelte";
  import { styr } from "../lib/styr.svelte";
  import type { Thread } from "../lib/types";
  import { byNeed, limit, project, shelf, sshFolder, status, TESTS, when } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Mark from "./Mark.svelte";

  let done = $state(false);
  let query = $state("");
  let now = $state(Date.now());
  onMount(() => {
    const beat = setInterval(() => (now = Date.now()), 30_000);
    return () => clearInterval(beat);
  });

  let width = $state(Number(localStorage.list) || 0);
  function size(to: number) {
    width = Math.min(480, Math.max(232, Math.round(to)));
    localStorage.list = width;
  }
  function drag(e: PointerEvent) {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    el.onpointermove = (m) => size(m.clientX);
    el.onpointerup = () => (el.onpointermove = null);
  }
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
    { id: "rest", name: "Senaste svar", threads: found.filter((t) => on(t) === "rest") },
    { id: "done", name: "Arkiverade", threads: found.filter((t) => on(t) === "done") },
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
  /** A thread the user has read stays where it is until they leave it. */
  const read = (t: Thread) => t.id === styr.held && shelf(t) === "rest";
  const lost = (t: Thread) => styr.outbox[t.id]?.some((o) => o.error);
  const mark = (t: Thread) => (t.archived ? "done" : t.state === "needs_you" ? "you" : t.state === "failed" ? "failed" : t.state === "working" ? "working" : t.unsent ? "you" : t.unread || t.question ? "unread" : "rest");
</script>

<nav aria-label="Trådar" style:width={width ? width + "px" : undefined}>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="edge" onpointerdown={drag} ondblclick={() => { width = 0; localStorage.removeItem("list"); }} title="Dra för att ändra bredden"></div>
  <div class="bar">
    <strong><Mark state="brand" />Styr</strong>
    <button class={["new", { here: !styr.current }]} onclick={() => styr.open(null)} title="Ny tråd (Ctrl+N)"><Icon name="plus" />Ny tråd</button>
  </div>
  <label class="search" title="Sök i namn och innehåll (Ctrl+K)"><Icon name="search" /><input bind:this={field} bind:value={query} placeholder="Sök i trådar" aria-label="Sök bland trådar" onkeydown={key} /><kbd>Ctrl K</kbd></label>
  <div class="scroll">
    {#each groups as g (g.id)}
      {#if g.threads.length}
        {#if g.id === "done"}
          <button class="head" onclick={() => (done = !done)} aria-expanded={done || !!query}><span class={["turn", { open: done || !!query }]}><Icon name="chevron" size={12} /></span>{g.name} <i>{g.threads.length}</i></button>
        {:else}<h2 class={["head", { you: g.id === "you" }]} title={g.id === "you" ? "Ctrl+J går till nästa" : undefined}>{g.name} <i>{g.threads.length}</i>{#if g.id === "you"}<kbd>Ctrl J</kbd>{/if}</h2>{/if}
        {#if g.id !== "done" || done || query}
          {#each g.threads as t (t.id)}
            <button class={["thread", { here: t.id === styr.current, waiting: t.state === "needs_you", strong: g.id === "you" && !read(t), at: !!query && flat[at] === t }]} {@attach (query ? flat[at] === t : t.id === styr.current) && into} aria-current={t.id === styr.current} onclick={() => go(t)} title={[t.title, status(t), t.cwd].filter(Boolean).join("\n")}>
              {const host = $derived(sshFolder(t.cwd)?.[1])}
              {const label = $derived(project(t.cwd))}
              <span class="signal"><Mark state={mark(t)} /></span>
              <span class="title">{t.title}{#if twins.has(t.title) && when(t.created, now) !== when(t.updated, now)}<i>{when(t.created, now)}</i>{/if}</span>
              <time>{when(t.state === "working" && t.activity ? t.activity.since : t.updated, now)}</time>
              {const summary = $derived(status(t))}
              <span class="details">
                <span class="project">{#if host}<span>{host}</span>{label.slice(host.length)}{:else}{label}{/if}</span>
                {#if drafts[t.id] && t.state !== "needs_you"}<span class="draft">Utkast</span>{/if}
                <span class="meta">
                {#if lines[t.id] && !named(t)}{lines[t.id]}
                {:else if lost(t)}<span class="you">Meddelandet kom inte fram</span>
                {:else if t.state === "needs_you" && t.wants?.what === "permission" && t.wants.text && /^(Bash|PowerShell)$/.test(t.wants.tool)}
                  <span class="you">Kommando <code>{t.wants.text}</code></span>
                {:else if summary}
                  <span class={[mark(t), { passed: t.pr?.checks === "passed" && summary === TESTS.passed }]}>{summary}</span>
                {/if}
                </span>
              </span>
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
  .edge { position: absolute; top: 0; bottom: 0; right: -3px; z-index: 5; width: 6px; cursor: col-resize; touch-action: none; }
  .edge:hover, .edge:active { background: rgb(119 186 255 / 25%); }
  nav { width: clamp(320px, 24vw, 440px); position: relative; display: flex; flex-direction: column; flex: none; padding: 0 12px; background: var(--side); border-right: 1px solid var(--line); }
  .bar, strong, .new, .signal { display: flex; align-items: center; }
  .bar { justify-content: space-between; padding: 18px 6px; }
  strong { gap: 10px; font-size: 23px; letter-spacing: -0.7px; }
  .new { gap: 6px; padding: 9px 12px; border-radius: var(--r-m); background: var(--raised); font-weight: 550; }
  .project { color: var(--text-2); font-weight: 450; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .project span { color: var(--muted); font-weight: 400; }
  .search:focus-within { border-color: var(--accent); }
  .search kbd { font-size: 11px; }
  .thread.waiting { background: rgb(243 188 112 / 7%); }
  .thread.waiting.here { background: var(--amber-bg); }
  .new:hover { background: var(--hover); }
  .thread:hover:not(.here) { background: rgb(255 255 255 / 4%); }
  .new.here { background: var(--accent-bg); color: var(--accent); }
  .thread.here { background: var(--raised); }
  .thread.at { outline: 1px solid var(--accent); outline-offset: -1px; }
  .search { border: 1px solid var(--line); border-radius: var(--r-m); background: var(--surface); display: flex; align-items: center; gap: 12px; height: 36px; padding: 0 12px; color: var(--muted); }
  .search input { flex: 1; min-width: 0; background: none; border: 0; color: var(--text); }
  .search input::placeholder { color: var(--muted); }
  .scroll { flex: 1; min-height: 0; overflow-y: auto; padding-bottom: 16px; }
  .head { display: flex; align-items: center; gap: 6px; padding: 16px 12px 8px; font-size: 13px; line-height: 16px; font-weight: 500; color: var(--muted); }
  /* A heading stays in sight, at the edge its threads are beyond. */
  h2.head { position: sticky; top: 0; bottom: 0; z-index: 1; background: var(--side); }
  @media (max-height: 640px) { h2.head { position: static; } }
  .signal { grid-area: 1 / 1; }
  .head.you { color: var(--amber); }
  .head i { font: 12px/18px var(--mono); opacity: .8; }
  .head kbd { margin-left: auto; font-size: 11px; font-weight: 400; color: var(--muted); }
  .turn { transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .title i { margin-left: 8px; font-style: normal; font-weight: 400; font-size: 12px; color: var(--muted); }
  .thread { scroll-margin-top: 48px; display: grid; grid-template-columns: 16px minmax(0, 1fr) auto; gap: 0 8px; margin-bottom: 4px; align-items: center; width: 100%; padding: 8px 12px; border-radius: var(--r-m); }
  .thread:focus-visible { outline-offset: -2px; }
  .title { grid-area: 1 / 2; font-weight: 480; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); }
  .strong .title, .here .title { color: var(--text); }
  .meta { margin-left: auto; max-width: 50%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: 13px; line-height: 18px; color: var(--muted); }
  .waiting .details { flex-wrap: wrap; }
  .waiting .meta { flex-basis: 100%; max-width: 100%; display: -webkit-box; -webkit-box-orient: vertical; white-space: normal; overflow-wrap: anywhere; -webkit-line-clamp: 2; line-clamp: 2; }
  .details { grid-area: 2 / 2 / 3 / -1; display: flex; gap: 0 8px; min-width: 0; align-items: baseline; }
  .draft { font-size: 12px; }
  @media (min-width: 1540px) { .title { font-size: 16px; } .project, .meta { font-size: 14px; } }
  .meta:empty { display: none; }
  .waiting .meta code { font-size: .95em; }
  .meta .you { color: var(--amber); }
  .draft { color: var(--text-2); }
  .meta .passed { color: var(--green); }
  .meta .failed { color: var(--red); }
  time { grid-area: 1 / 3; justify-self: end; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
  .toast { display: flex; align-items: baseline; gap: 12px; margin: 8px 0 12px; padding: 10px 12px; border-radius: var(--r-m); background: var(--raised); border: 1px solid var(--line-strong); }
  .toast span { flex: 1; overflow-wrap: anywhere; }
  .toast button { color: var(--accent); font-weight: 500; }
  .limit { border-top: 1px solid var(--line); font-size: 12px; line-height: 16px; }
  p { padding: 12px; color: var(--muted); }
  @media (max-width: 960px) {
    .title { grid-column-end: -1; }
    time { grid-row: 2; align-self: start; }
    .project { max-width: calc(100% - 40px); }
    .details { flex-wrap: wrap; }
    .meta { flex-basis: 100%; max-width: none; margin: 0; }
    .title { white-space: normal; overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; }
  }
  @media (max-height: 640px) {
    .bar { padding: 8px 4px; }
    .new { padding: 4px 8px; }
    .head { padding: 8px 8px 4px; }
    .thread { padding: 4px 8px; gap: 0 4px; margin: 0; }
    .title, .project, .meta { font-size: 13px; line-height: 16px; }
  }
</style>
