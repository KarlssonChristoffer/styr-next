<!-- All threads, by whose turn it is. -->
<script lang="ts">
  import { onMount } from "svelte";
  import { drafts } from "../lib/drafts.svelte";
  import { found as earlier } from "../lib/earlier.svelte";
  import { styr } from "../lib/styr.svelte";
  import { version } from "../../package.json";
  import type { Thread } from "../lib/types";
  import { warning } from "../lib/limit";
  import { byNeed, project, shelf, sshFolder, status, when } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Mark from "./Mark.svelte";

  // In a narrow window the list and the chat cover each other. `onchat` says that the user is done with the list.
  let { onchat, covered }: { onchat: () => void; covered: boolean } = $props();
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
    const replaced = new AbortController();
    const timer = setTimeout(async () => {
      const said = await styr.search(q, replaced.signal);
      if (!replaced.signal.aborted) lines = said;
    }, 120);
    return () => {
      clearTimeout(timer);
      replaced.abort();
    };
  });
  const named = (t: Thread) => `${t.title} ${t.cwd} ${t.branch ?? ""}`.toLowerCase().includes(query.trim().toLowerCase());
  const found = $derived(styr.list.filter((t) => named(t) || lines[t.id]));
  const groups = $derived([
    { id: "you", name: "Needs you", threads: found.filter((t) => shelf(t) === "you").sort(byNeed) },
    { id: "working", name: "Working", threads: found.filter((t) => shelf(t) === "working") },
    { id: "rest", name: "Recent replies", threads: found.filter((t) => shelf(t) === "rest") },
    { id: "done", name: "Archived", threads: found.filter((t) => shelf(t) === "done") },
  ]);
  /** Names more than one thread has. Those also show when they began. */
  const twins = $derived.by(() => {
    const seen = new Set<string>();
    return new Set(styr.list.filter((t) => !t.archived).map((t) => t.title).filter((n) => seen.has(n) || !seen.add(n)));
  });
  const flat = $derived(groups.flatMap((g) => g.threads));
  export function find(text?: string) {
    if (text) query = text.replace(/\s+/g, " ").trim();
    field.focus();
    field.select();
  }
  function leave() {
    onchat();
    document.querySelector<HTMLElement>("main textarea")?.focus();
  }
  function go(t: Thread) {
    styr.seek = lines[t.id] ? query.trim().toLowerCase() : "";
    styr.open(t.id);
    onchat();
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
  // A read receipt can move the selected row to another group. Keep the viewport on the queue.
  const follow = (t: Thread) => t.id === styr.current && !(t.id === styr.held && shelf(t) === "rest");
  const lost = (t: Thread) => styr.outbox[t.id]?.some((o) => o.error);
  const mark = (t: Thread) => (t.archived ? "done" : t.state === "needs_you" ? "you" : t.limit?.wait ? "working" : t.state === "failed" ? (t.error ? "failed" : "you") : t.state === "working" ? "working" : t.unsent || t.question ? "you" : t.unread ? "unread" : "rest");
</script>

<nav class={{ covered }} aria-label="Threads" style:width={width ? width + "px" : undefined}>
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div class="edge" onpointerdown={drag} ondblclick={() => { width = 0; localStorage.removeItem("list"); }} title="Drag to resize"></div>
  <div class="bar">
    <strong><Mark state="brand" />Styr</strong>
    <button class={["new", { here: !styr.current }]} onclick={() => (styr.open(null), onchat())} title="New thread (Ctrl+N)"><Icon name="plus" />New thread{#if earlier.new?.length}<span class="draft">Draft</span>{/if}</button>
  </div>
  <label class="search" title="Search titles and messages (Ctrl+K)"><Icon name="search" /><input bind:this={field} bind:value={query} placeholder="Search threads" aria-label="Search threads" onkeydown={key} /><kbd>Ctrl K</kbd></label>
  <div class="scroll">
    {#each groups as g (g.id)}
      {#if g.threads.length}
        {#if g.id === "done"}
          <button class="head" onclick={() => (done = !done)} aria-expanded={done || !!query}><span class={["turn", { open: done || !!query }]}><Icon name="chevron" size={12} /></span>{g.name} <i>{g.threads.length}</i></button>
        {:else}<h2 class={["head", { you: g.id === "you" }]} title={g.id === "you" ? "Ctrl+J goes to the next thread" : undefined}>{g.name} <i>{g.threads.length}</i>{#if g.id === "you"}<kbd>Ctrl J</kbd>{/if}</h2>{/if}
        {#if g.id !== "done" || done || query}
          {#each g.threads as t (t.id)}
            <button class={["thread", { here: t.id === styr.current, waiting: t.state === "needs_you", strong: g.id === "you", at: !!query && flat[at] === t }]} {@attach (query ? flat[at] === t : follow(t)) && into} aria-current={t.id === styr.current} onclick={() => go(t)} title={[t.title, status(t), t.cwd].filter(Boolean).join("\n")}>
              {const host = $derived(sshFolder(t.cwd)?.[1])}
              {const label = $derived(project(t.cwd))}
              <span class={["signal", mark(t)]} aria-hidden="true"></span>
              <span class="title">{t.title}{#if twins.has(t.title) && when(t.created, now) !== when(t.updated, now)}<i>{when(t.created, now)}</i>{/if}</span>
              <time>{when(t.state === "working" && t.activity ? t.activity.since : t.updated, now)}</time>
              {const summary = $derived(status(t))}
              <span class="details">
                <span class="origin">
                  <span class="project">{#if host}<span>{host}</span>{label.slice(host.length)}{:else}{label}{/if}</span>
                  {#if drafts[t.id] && t.state !== "needs_you"}<span class="draft">Draft</span>{/if}
                </span>
                <span class="meta">
                {#if lines[t.id] && !named(t)}{lines[t.id]}
                {:else if lost(t)}Message not sent
                {:else if t.state === "needs_you" && t.wants?.what === "permission" && t.wants.text && /^(Bash|PowerShell)$/.test(t.wants.tool)}
                  Command needs approval
                {:else if summary}
                  {summary}
                {/if}
                </span>
              </span>
            </button>
          {/each}
        {/if}
      {/if}
    {/each}
    {#if query && !found.length}<p>No matches</p>{/if}
  </div>
  {#if styr.toast}
    <div class="toast" role="status"><span>{styr.toast.text}</span>{#if styr.toast.undo}<button onclick={() => (styr.toast?.undo?.(), (styr.toast = null))}>Undo</button>{/if}</div>
  {/if}
  {#if warning(styr.limit, now)}<p class="limit">{warning(styr.limit, now)}</p>{/if}
  {#if styr.otherVersion}<p class="versions" role="status">This window is version {version} and the server is {styr.otherVersion}. Update Styr and restart the server.</p>{/if}
</nav>

<style>
  @media (max-width: 960px) { nav { width: 232px !important; } }
  .edge { position: absolute; top: 0; bottom: 0; right: -3px; z-index: 5; width: 6px; cursor: col-resize; touch-action: none; }
  .edge:hover, .edge:active { background: color-mix(in srgb, var(--accent) 25%, transparent); }
  nav { container-type: inline-size; width: clamp(320px, 24vw, 440px); position: relative; display: flex; flex-direction: column; flex: none; padding: 0 12px; background: var(--side); border-right: 1px solid var(--line); }
  .bar, strong, .new { display: flex; align-items: center; }
  .bar { justify-content: space-between; padding: 12px 4px 12px 10px; }
  strong { gap: 8px; font-size: 19px; letter-spacing: -0.5px; font-weight: 600; }
  .new { gap: 6px; padding: 7px 10px; border-radius: var(--r-m); color: var(--text-2); font-weight: 500; }
  .origin { display: flex; align-items: baseline; gap: 6px; flex: 1 1 auto; min-width: 0; }
  .project { color: var(--text-2); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .project span { color: var(--muted); font-weight: 400; }
  .search:focus-within { border-color: var(--accent); }
  .search kbd { font-size: 11px; }
  .new:hover, .thread:hover:not(.here) { background: var(--hover); }
  .new.here, .thread.here { background: var(--raised); color: var(--text); }
  .thread.at { outline: 1px solid var(--accent); outline-offset: -1px; }
  .search { border: 1px solid var(--line); border-radius: var(--r-m); background: var(--surface); display: flex; align-items: center; gap: 8px; height: 34px; padding: 0 10px; color: var(--muted); }
  .search input { flex: 1; min-width: 0; background: none; border: 0; color: var(--text); }
  .search input::placeholder { color: var(--muted); }
  .scroll { flex: 1; min-height: 0; overflow-y: auto; padding-bottom: 16px; }
  .head { display: flex; align-items: center; gap: 6px; padding: 14px 10px 6px; font-size: 13px; line-height: 18px; font-weight: 550; color: var(--muted); }
  /* A heading stays in sight, at the edge its threads are beyond. */
  h2.head { position: sticky; top: 0; bottom: 0; z-index: 1; background: var(--side); }
  @media (max-height: 640px) { h2.head { position: static; } }
  .signal { grid-area: 1 / 3; width: 7px; height: 7px; border-radius: 50%; }
  .signal.you { background: var(--amber); }
  .signal.unread { background: var(--accent); }
  .signal.failed { background: var(--red); }
  .signal.working { border: 2px solid var(--muted); }
  .head.you { color: var(--text-2); font-weight: 600; }
  .head i { font: 400 12px/18px var(--font); font-variant-numeric: tabular-nums; color: var(--muted); }
  .head kbd { margin-left: auto; font-size: 11px; font-weight: 400; color: var(--muted); }
  .turn { transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .title i { margin-left: 8px; font-style: normal; font-weight: 400; font-size: 12px; color: var(--muted); }
  .thread { scroll-margin-top: 48px; display: grid; grid-template-columns: minmax(0, 1fr) auto 7px; gap: 1px 8px; margin-bottom: 2px; align-items: center; width: 100%; padding: 7px 10px; border-radius: var(--r-m); }
  .thread:focus-visible { outline-offset: -2px; }
  .title { grid-area: 1 / 1; font-weight: 450; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); }
  .strong .title { color: var(--text); font-weight: 520; }
  .here .title { color: var(--text); font-weight: 600; }
  .meta { max-width: 55%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--muted); }
  .waiting .details { flex-wrap: wrap; }
  .waiting .meta { max-width: 100%; display: -webkit-box; -webkit-box-orient: vertical; white-space: normal; overflow-wrap: anywhere; -webkit-line-clamp: 2; line-clamp: 2; }
  .details { grid-area: 2 / 1 / 3 / -1; font-size: 13px; line-height: 18px; display: flex; gap: 0 8px; min-width: 0; align-items: baseline; }
  .draft { font-size: 12px; color: var(--text-2); }
  .versions { padding: 8px 12px; border-top: 1px solid var(--line); font-size: 12px; color: var(--amber); }
  @media (min-width: 1540px) { .title { font-size: 16px; } .details { font-size: 14px; line-height: 20px; } }
  .meta:empty { display: none; }
  time { grid-area: 1 / 2; justify-self: end; font-size: 12px; color: var(--muted); font-variant-numeric: tabular-nums; }
  .toast { display: flex; align-items: baseline; gap: 12px; margin: 8px 0 12px; padding: 10px 12px; border-radius: var(--r-m); background: var(--raised); border: 1px solid var(--line-strong); }
  .toast span { flex: 1; overflow-wrap: anywhere; }
  .toast button { color: var(--accent); font-weight: 500; }
  .limit { border-top: 1px solid var(--line); font-size: 12px; line-height: 16px; }
  p { padding: 12px; color: var(--muted); }
  @container (max-width: 275px) {
    .title { grid-column-end: 3; white-space: normal; overflow-wrap: anywhere; display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 2; line-clamp: 2; }
    time { grid-area: 2 / 2 / 3 / -1; }
    .details { display: contents; }
    .origin { grid-area: 2 / 1; }
    .meta { grid-area: 3 / 1 / 4 / -1; max-width: none; }
  }
  @media (max-height: 640px) {
    .bar { padding: 8px 4px; }
    .new { padding: 4px 8px; }
    .head { padding: 8px 8px 4px; }
    .thread { padding: 4px 8px; gap: 0 4px; margin: 0; }
    .title, .details { font-size: 13px; line-height: 16px; }
  }
  @media (width < 552px) {
    nav { width: 100% !important; min-height: 0; border: 0; }
    .edge { display: none; }
    nav.covered { visibility: hidden; z-index: 1; }
    /* Notices have their place in the list, but must be seen from the chat too. Over its title, away from the decisions. */
    nav.covered .toast { visibility: visible; position: absolute; inset: 0 8px auto; margin: 4px 0; padding: 6px 12px; box-shadow: 0 8px 24px rgb(0 0 0 / 35%); }
  }
</style>
