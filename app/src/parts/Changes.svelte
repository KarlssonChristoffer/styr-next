<!-- What the thread changed: one quiet line when the agent rests, and a view with every file behind it. Only looks. -->
<script lang="ts" module>
  import type { Answer } from "../lib/changes";

  /** What each thread said last, and at which turn, so going back and forth between threads reads nothing again. */
  const known = new Map<string, { at: number; answer: Answer }>();
</script>

<script lang="ts">
  import { flushSync, untrack } from "svelte";
  import { answer as read, compared, headline, kind, remarks, why, type ChangedFile } from "../lib/changes";
  import { patch, visible } from "../lib/diff";
  import { styr } from "../lib/styr.svelte";
  import type { Thread } from "../lib/types";
  import Icon from "./Icon.svelte";
  import Lines from "./Lines.svelte";

  let { thread }: { thread: Thread } = $props();
  const resting = $derived(thread.state === "idle" || thread.state === "failed");
  /** Only a new time counts, not every message about the thread. */
  const updated = $derived(thread.updated);
  const last = known.get(untrack(() => thread.id));
  let got = $state.raw<Answer>(last?.answer ?? null);
  let problem = $state("");
  let looking = $state(false);
  let view: HTMLDialogElement;
  /** A closed view has nothing in it, so it costs nothing while the user chats. */
  let shown = $state(false);
  let wanted: AbortController | undefined;
  const all = $derived(got && "all" in got ? got.all : null);
  const no = $derived(got && "no" in got ? got.no : "");

  /** Files the user has opened or closed. The others are open as long as there is little to read. */
  let chosen = $state<Record<string, boolean>>({});
  const EASY = 400;
  const files = $derived.by(() => {
    let read = 0;
    return (all?.files ?? []).map((file) => {
      const lines = file.patch ? patch(file.patch) : [];
      const key = `${file.kind} ${file.path}`;
      read += lines.length;
      return { file, key, lines, open: chosen[key] ?? (lines.length > 0 && read <= EASY) };
    });
  });

  // When a thread is opened, when a turn in it ends and when files were put back. The server stops reading if the user leaves or the agent goes on.
  $effect(() => {
    if (!resting || !styr.changesKnown || styr.link !== "on") return;
    void updated;
    untrack(() => {
      if (view.open || known.get(thread.id)?.at !== thread.updated) void look();
    });
    return () => wanted?.abort();
  });

  async function look() {
    wanted?.abort();
    const mine = (wanted = new AbortController());
    const { id, updated } = thread;
    looking = true;
    try {
      const said = read(await styr.changes(id, view.open, mine.signal));
      if (mine.signal.aborted) return;
      problem = "";
      got = said;
      // The quiet line needs no lines.
      const short = said && "all" in said ? { all: { ...said.all, files: said.all.files.map((f) => ({ ...f, patch: undefined })) } } : said;
      known.set(id, { at: updated, answer: short });
    } catch (e) {
      if (!mine.signal.aborted) problem = (e as Error).message;
    } finally {
      if (wanted === mine) looking = false;
    }
  }
  function show() {
    flushSync(() => (shown = true));
    view.showModal();
    void look();
  }
  const name = (f: ChangedFile) => visible(f.path).replaceAll("\t", "⟨U+0009⟩");
</script>

{#snippet sum(plus: number, minus: number)}{#if plus || minus}<span class="count"><b>+{plus}</b> <s>−{minus}</s></span>{/if}{/snippet}

{#if resting && styr.changesKnown}
  <div class="line">
    {#if all}
      <button onclick={show} aria-haspopup="dialog">{headline(all)}{@render sum(all.plus, all.minus)}<Icon name="chevron" size={14} /></button>
    {:else if no}
      <span>{why(no)}</span>
      {#if no === "slow" || no === "failed"}<button onclick={look} disabled={looking}>Try again</button>{/if}
    {/if}
  </div>
{/if}

<!-- Its keys are its own. Esc must not reach the thread, where it stops the agent. -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<dialog bind:this={view} onkeydown={(e) => e.stopPropagation()} onclose={() => (shown = false)} onpointerdown={(e) => e.target === view && view.close()} aria-labelledby="changes-title">
  {#if shown && all}
    <header>
      <h2 id="changes-title">{headline(all)}{@render sum(all.plus, all.minus)}</h2>
      <button class="btn quiet" onclick={look} disabled={looking}>{looking ? "Reading…" : "Refresh"}</button>
      <button class="btn quiet" onclick={() => view.close()}>Close</button>
    </header>
    <!-- Has the focus first, so the usual keys scroll it. -->
    <!-- svelte-ignore a11y_autofocus, a11y_no_noninteractive_tabindex -->
    <div class="all" tabindex="0" role="region" aria-label="Changed files" autofocus>
      {#if problem}<p class="bad" role="alert">Could not read the changes again. {problem}</p>{/if}
      {#if !resting}<p class="state" role="status">{thread.state === "needs_you" ? "The agent is waiting for you. Close this to answer." : "The agent is working. This is from before, and is read again when it is done."}</p>{/if}
      {#each compared(all) as line (line)}<p>{line}</p>{/each}
      <p>Files that Git ignores are not included.</p>
      <ul>
        {#each files as { file, key, lines, open }, i (i)}
          <li>
            <button class="file" onclick={() => (chosen[key] = !open)} aria-expanded={open}>
              <span class={["turn", { open }]}><Icon name="chevron" size={14} /></span>
              <span class="path">{#if file.old}{visible(file.old)} → {/if}{name(file)}</span>
              <span class={["kind", { odd: file.kind === "conflict" || file.kind === "undone" }]}>{kind(file)}{file.mixed ? ", also before" : ""}</span>
              {@render sum(file.plus, file.minus)}
            </button>
            {#if open}
              <div class="more">
                {#each remarks(file) as line (line)}<p>{line}</p>{/each}
                {#if lines.length}<Lines {lines} />{/if}
              </div>
            {/if}
          </li>
        {/each}
      </ul>
    </div>
  {:else if shown && no}
    <header>
      <h2 id="changes-title">{why(no)}</h2>
      <button class="btn quiet" onclick={() => view.close()}>Close</button>
    </header>
  {/if}
</dialog>

<style>
  .line { display: flex; align-items: center; gap: 8px; min-height: 32px; padding: 0 4px; font-size: 13px; line-height: 16px; color: var(--muted); }
  .line button { display: flex; align-items: center; gap: 6px; height: 28px; padding: 0 8px; margin-left: -8px; border-radius: var(--r-s); }
  .line span + button { margin-left: 0; color: var(--text-2); }
  .line button:hover { background: var(--hover); color: var(--text); }
  .count { flex: none; font-size: 12px; font-weight: 400; font-variant-numeric: tabular-nums; white-space: nowrap; }
  .count b { font-weight: 400; color: var(--green); }
  .count s { text-decoration: none; color: var(--red); }
  dialog { width: min(1040px, 100vw - 48px); height: calc(100vh - 48px); max-width: none; max-height: none; margin: auto; padding: 0; border: 1px solid var(--line-strong); border-radius: var(--r-l); background: var(--bg); color: var(--text); }
  dialog[open] { display: flex; flex-direction: column; }
  dialog::backdrop { background: rgb(0 0 0 / 60%); }
  header { display: flex; align-items: center; gap: 4px; padding: 12px 12px 12px 24px; border-bottom: 1px solid var(--line); }
  h2 { flex: 1; min-width: 0; display: flex; flex-wrap: wrap; align-items: baseline; gap: 0 12px; font-size: 16px; line-height: 24px; font-weight: 600; }
  .all { flex: 1; min-height: 0; overflow-y: auto; padding: 16px 24px 24px; }
  .all:focus-visible { outline: 1px solid var(--muted); outline-offset: -1px; border-radius: 0 0 var(--r-l) var(--r-l); }
  p { color: var(--muted); font-size: 13px; line-height: 20px; max-width: 80ch; }
  .state { color: var(--text); }
  .bad { color: var(--red); }
  ul { margin: 16px 0 0; padding: 0; list-style: none; }
  li { border-top: 1px solid var(--line); }
  .file { display: flex; align-items: center; gap: 4px 8px; width: 100%; min-height: 36px; padding: 6px 0; font-size: 13px; }
  .file:hover { background: var(--hover); }
  .file:focus-visible { outline-offset: -2px; }
  .turn { display: grid; place-items: center; width: 16px; flex: none; color: var(--muted); transition: transform 120ms; }
  .turn.open { transform: rotate(90deg); }
  .path { flex: 1; min-width: 0; font-family: var(--mono); font-size: 12px; overflow-wrap: anywhere; white-space: pre-wrap; }
  .kind { flex: none; color: var(--muted); font-size: 12px; }
  .odd { color: var(--amber); }
  .more { --lines-height: none; margin: 0 0 12px 24px; border-radius: var(--r-m); background: var(--side); overflow: hidden; }
  .more p { padding: 8px 12px; }
  .more p + p { padding-top: 0; }
  @media (width < 552px) {
    dialog { width: 100vw; height: 100vh; border: 0; border-radius: 0; }
    header { padding: 8px 4px 8px 16px; }
    .all { padding: 12px 16px 16px; }
    .file { flex-wrap: wrap; }
    .path { flex-basis: calc(100% - 24px); }
    .kind { margin-left: 24px; }
    .more { margin-left: 0; }
  }
</style>
