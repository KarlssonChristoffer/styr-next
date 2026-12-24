<!-- Finds words in the open thread. A dialog, so that the message box and the questions leave its keys alone, but the
     thread behind it can still be read and used. -->
<script lang="ts">
  import { onDestroy, tick, untrack } from "svelte";
  import { around, Finder, fold, places, shown, type Hit } from "../lib/find";
  import { found } from "../lib/found.svelte";
  import { firstBelow, marks } from "../lib/marks";
  import { styr } from "../lib/styr.svelte";
  import type { Thread } from "../lib/types";
  import Icon from "./Icon.svelte";
  import type Transcript from "./Transcript.svelte";

  let { thread, transcript, focusComposer }: { thread: Thread; transcript: () => Transcript; focusComposer: () => void } = $props();
  let open = $state(false);
  let query = $state("");
  let field = $state<HTMLInputElement>();
  const words = $derived(fold(query.trim()));

  const finder = new Finder();
  let hits = $state.raw<Hit[]>([]);
  /** The match the user is at, and which one it is in its item. */
  let here = $state.raw<{ hit: Hit; nth: number }>();
  /** Where the search goes on from: the last match, or what was in sight when the box opened. */
  let from = { at: 0, offset: 0 };
  let counting = $state(false);
  /** For a screen reader. It says only what the user asked for, not every match an agent writes. */
  let told = $state("");
  const total = $derived(hits.reduce((n, h) => n + h.n, 0));
  const number = $derived.by(() => {
    let before = 0;
    for (const h of hits) {
      if (h.id === here?.hit.id) return before + Math.min(here.nth, h.n - 1) + 1;
      before += h.n;
    }
    return 0;
  });
  const count = (n: number) => n.toLocaleString("en-GB");
  const matches = $derived(!total ? "No matches" : number ? `${count(number)} of ${count(total)}` : total === 1 ? "1 match" : `${count(total)} matches`);

  let turn = 0;
  /** Lets the window draw and take keys. A timer would wait longer than that. */
  const pause = () =>
    new Promise<void>((ok) => {
      const { port1, port2 } = new MessageChannel();
      port1.onmessage = () => (port1.close(), ok());
      port2.postMessage(0);
    });
  /**
   * Counts the matches, a few milliseconds at a time so that nothing waits for it. False when a later count took over.
   * `first` gets the nearest match as soon as it is found.
   */
  async function look(first?: (hit: Hit, nth: number) => void): Promise<boolean> {
    const mine = ++turn;
    const { rows, told } = transcript().searched();
    const work = finder.look(rows, words, thread.cwd, told, from.at);
    let step = work.next();
    for (let since = performance.now(); !step.done; step = work.next()) {
      if (step.value && first) {
        const hit = step.value;
        const nth = hit.at > from.at ? 0 : hit.at < from.at ? hit.n - 1 : offsets(hit).all.findIndex((o) => o >= from.offset);
        if (nth >= 0) {
          first(hit, nth);
          first = undefined;
        }
      }
      if (performance.now() - since < 8) continue;
      await pause();
      if (mine !== turn) return false;
      since = performance.now();
    }
    hits = step.value;
    return true;
  }
  /** The last thing the user asked for. The next step waits for it. */
  let asked: Promise<unknown> = Promise.resolve();
  async function search(go: boolean) {
    counting = !!words;
    if (!words) {
      turn++;
      [hits, here, told, found.id] = [[], undefined, "", 0];
      return;
    }
    here = undefined;
    let there: Promise<void> | undefined;
    if (!(await look(go ? (hit, nth) => (there = visit(hit, nth)) : undefined))) return;
    counting = false;
    // The only matches can be before the place in the item where the search went on from.
    if (total && go && !there) there = nearest(1);
    if (!total) found.id = 0;
    await there;
    tell();
  }
  // What an agent writes is counted now and then, and never moves the user.
  let [due, busy] = [false, false];
  async function recount() {
    due = true;
    if (busy) return;
    busy = true;
    while (due && open && words) {
      await new Promise((ok) => setTimeout(ok, 300));
      due = counting;
      if (!counting && open && words) await look();
    }
    busy = false;
  }
  $effect(() => {
    void [styr.talks[thread.id]?.rev, styr.outbox[thread.id]?.length];
    if (open && words) untrack(() => void recount());
  });

  const offsets = (h: Hit) => {
    const text = shown(h.item, thread.cwd, !transcript().searched().told.has(h.item.id));
    return { text, all: places(fold(text), words) };
  };
  /** The first match from where the search goes on, else the closest one before it. */
  async function nearest(by: number) {
    const next = hits.findIndex((h) => h.at > from.at || (h.at === from.at && offsets(h).all.some((o) => o >= from.offset)));
    const at = by > 0 ? next : next < 0 ? -1 : next - 1;
    const hit = hits.at(at)!;
    const nth = by < 0 || next < 0 ? hit.n - 1 : hit.at > from.at ? 0 : offsets(hit).all.findIndex((o) => o >= from.offset);
    await visit(hit, nth);
    tell();
  }
  function step(by: number) {
    asked = asked.then(async () => {
      if (!open || !total) return;
      const i = hits.findIndex((h) => h.id === here?.hit.id);
      if (i < 0) return nearest(by);
      const nth = Math.min(here!.nth, hits[i].n - 1) + by;
      const next = nth >= 0 && nth < hits[i].n ? hits[i] : hits[(i + by + hits.length) % hits.length];
      await visit(next, next === hits[i] && nth >= 0 && nth < next.n ? nth : by > 0 ? 0 : next.n - 1);
      tell();
    });
  }
  let line = "";
  function tell() {
    told = here ? `Match ${matches}. ${line}` : matches;
  }
  async function visit(hit: Hit, nth: number) {
    const { text, all } = offsets(hit);
    const offset = all[Math.min(nth, all.length - 1)] ?? 0;
    here = { hit, nth };
    from = { at: hit.at, offset };
    found.id = hit.id;
    line = ({ user: "You: ", text: "Agent: " }[hit.item.kind as string] ?? "") + around(text, offset);
    const row = await transcript().draw(hit.row, true);
    if (!open || here?.hit !== hit || !row) return;
    transcript().bring(paint() ?? row);
  }

  /** Marks the matches in sight, and returns the one the user is at if it is drawn. */
  function paint(): Range | undefined {
    const { view } = transcript().searched();
    const edge = view.getBoundingClientRect();
    const rows = view.querySelectorAll(".row[data-key]");
    const all: Range[] = [];
    for (let i = firstBelow(rows, edge.top); i < rows.length && all.length < 2000 && rows[i].getBoundingClientRect().top < edge.bottom; i++) all.push(...marks(rows[i], words));
    const row = here && view.querySelector(`.row[data-key="${here.hit.row}"]`);
    const own = row ? marks(row.querySelector(`[data-item="${here!.hit.id}"]`) ?? row, words) : [];
    const at = own[Math.min(here?.nth ?? 0, own.length - 1)];
    if (CSS.highlights) {
      // Older browsers have no highlights; the place is still right.
      CSS.highlights.set("found", new Highlight(...all.slice(0, 2000)));
      const one = new Highlight(...(at ? [at] : []));
      one.priority = 1;
      CSS.highlights.set("here", one);
    }
    return at;
  }
  function clear() {
    CSS.highlights?.delete("found");
    CSS.highlights?.delete("here");
  }
  // Marks follow the text as it scrolls and as it is written, in the same frame.
  $effect(() => {
    if (!open || !words) return;
    const { view } = untrack(() => transcript().searched());
    let frame = 0;
    const soon = () => (frame ||= requestAnimationFrame(() => ((frame = 0), paint())));
    const watch = new MutationObserver(soon);
    watch.observe(view, { childList: true, characterData: true, subtree: true });
    view.addEventListener("scroll", soon);
    soon();
    return () => {
      watch.disconnect();
      view.removeEventListener("scroll", soon);
      cancelAnimationFrame(frame);
      clear();
    };
  });

  let before: Element | null = null;
  let release: ((back: boolean) => Promise<void>) | undefined;
  async function show() {
    const listing = styr.listing;
    if (listing) styr.show(false);
    if (!open) {
      before = listing ? null : document.activeElement;
      const { rows, view } = transcript().searched();
      const drawn = view.querySelectorAll<HTMLElement>(".row[data-key]");
      const top = drawn[firstBelow(drawn, view.getBoundingClientRect().top)]?.dataset.key;
      from = { at: 0, offset: 0 };
      for (const r of rows) {
        if (String(r.key) === top) break;
        from.at += "tools" in r ? r.tools.length : 1;
      }
      release = transcript().still();
      open = true;
      if (words) asked = search(false);
    }
    await tick();
    field?.focus();
    field?.select();
  }
  /** `back` returns to where the user was. Otherwise the match stays in sight, and open. */
  function close(back: boolean) {
    if (back) found.id = 0;
    open = false;
    turn++;
    [here, told, counting] = [undefined, "", false];
    void release?.(back);
    if (before instanceof HTMLElement && before !== document.body && before.isConnected && !before.matches(":disabled")) before.focus({ preventScroll: true });
    else if (before !== document.body) focusComposer();
  }
  onDestroy(() => {
    turn++;
    open = false;
  });

  const mac = /^Mac/.test(navigator.platform);
  function key(e: KeyboardEvent) {
    if (e.isComposing || e.key !== "Enter" || e.target !== field) return;
    e.preventDefault();
    e.stopPropagation();
    step(e.shiftKey ? -1 : 1);
  }
  function keys(e: KeyboardEvent) {
    if (e.altKey) return;
    if (e.key.toLowerCase() === "f" && !e.shiftKey && (mac ? e.metaKey : e.ctrlKey)) void show();
    else if (e.key === "F3" && !e.ctrlKey && !e.metaKey) {
      if (!open) void show();
      step(e.shiftKey ? -1 : 1);
    } else return;
    e.preventDefault();
  }
  /** The Escape that closed the box may still be held. It must not go on to stop the agent. */
  let closing = false;
  function escape(e: KeyboardEvent) {
    if (!e.repeat) closing = false;
    if (e.key !== "Escape" || styr.listing || e.isComposing) return;
    // In the message box and in a question Escape has its own meaning.
    const el = e.target as Element;
    if (!closing && !(open && (el === document.body || el.closest(".find, .talk") && !el.closest("dialog:not(.find)")))) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    if (!closing) close(true);
    closing = true;
  }
</script>

<svelte:window onkeydowncapture={escape} onkeydown={keys} />

{#if open}
  <!-- A click on a button leaves the keyboard in the field, so that Enter goes on. -->
  <dialog open class="find" aria-label="Find in thread" onkeydown={key} onmousedown={(e) => (e.target as Element).closest("button") && e.preventDefault()}>
    <label><Icon name="search" /><input bind:this={field} bind:value={query} oninput={() => (asked = search(true))} placeholder="Find in thread" aria-label="Find in thread" autocomplete="off" spellcheck="false" /></label>
    <span class={["count", { counting }]}>{!words ? "" : counting ? "Searching" : matches}</span>
    <button class="icon-btn" onclick={() => step(-1)} aria-label="Previous match" title="Previous match (Shift+Enter)"><Icon name="up" /></button>
    <button class="icon-btn" onclick={() => step(1)} aria-label="Next match" title="Next match (Enter)"><Icon name="down" /></button>
    <button class="icon-btn" onclick={() => close(false)} aria-label="Close and stay here" title="Close and stay here. Escape goes back to where you were."><Icon name="x" /></button>
    <span class="told" role="status">{told}</span>
  </dialog>
{/if}

<style>
  /* Above the text instead of over it, so it never hides a match. */
  .find { position: sticky; top: 0; z-index: 2; flex: none; display: flex; align-items: center; gap: 4px; width: 100%; max-width: none; margin: 0; padding: 6px max(24px, (100% - var(--column)) / 2); border: 0; border-bottom: 1px solid var(--line); background: var(--bg); color: var(--text); }
  label { display: flex; align-items: center; gap: 8px; flex: 0 1 400px; min-width: 0; height: 32px; padding: 0 10px; border: 1px solid var(--line); border-radius: var(--r-m); background: var(--surface); color: var(--muted); }
  label:focus-within { border-color: var(--accent); }
  input { flex: 1; min-width: 0; border: 0; background: none; color: var(--text); }
  input::placeholder { color: var(--muted); }
  button { flex: none; }
  .count { flex: none; padding: 0 8px; font-size: 13px; color: var(--text-2); font-variant-numeric: tabular-nums; white-space: nowrap; }
  .count:empty { display: none; }
  .counting { color: var(--muted); animation: late 0.2s 0.2s both; }
  @keyframes late { from { opacity: 0; } }
  .told { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
  @media (max-height: 640px) { .find { padding: 4px max(16px, (100% - var(--column)) / 2); } }
</style>
