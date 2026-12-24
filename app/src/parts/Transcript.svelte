<!-- What has been said and done in a thread. Follows the end while the user is there, and stays put when they read. -->
<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { styr } from "../lib/styr.svelte";
  import type { Item, Thread, ToolItem, UserItem } from "../lib/types";
  import { keepsList } from "../lib/steps";
  import { ago, decisions, GO_ON, plain, took, unmarked, waits } from "../lib/words";
  import Answered from "./Answered.svelte";
  import Icon from "./Icon.svelte";
  import Mine from "./Mine.svelte";
  import Reply from "./Reply.svelte";
  import Tools from "./Tools.svelte";
  import UndoHere from "./UndoHere.svelte";

  let { thread, ontakeback }: { thread: Thread; ontakeback: (message: UserItem) => void } = $props();
  const items = $derived(styr.talks[thread.id]?.items);
  const out = $derived(styr.outbox[thread.id] ?? []);

  const marks = $derived(styr.undo.marks(thread.id, items ?? []));

  type Row = { key: number; item: Exclude<Item, ToolItem> } | { key: number; tools: ToolItem[] };
  /** How many rows a long thread shows before asking for more. */
  const place = untrack(() => styr.places.get(thread.id));
  let most = $state(place?.most ?? 120);
  const decided = $derived(decisions(items ?? []));
  const waited = $derived(waits(items ?? []));
  // Whole updates replace the item. Keep the same keyed row for every untouched item
  // so Svelte skips its contents. Streaming text mutates in place and stays reactive.
  type Single = Exclude<Item, ToolItem>;
  const singles = new WeakMap<Single, { key: number; item: Single; checked?: string; blank?: boolean }>();
  function single(item: Single) {
    let row = singles.get(item);
    const checked = item.kind === "text" && item.done ? item.text : undefined;
    if (!row || row.checked !== checked) {
      row = { key: item.id, item, checked, blank: checked?.trim() === "" };
      singles.set(item, row);
    }
    return row;
  }

  const history = $derived.by(() => {
    const all: Row[] = [];
    // Messages the agent has not read yet stay last, whatever it does meanwhile.
    const pending: Row[] = [];
    let waiting = 0;
    let lastQueued: Row | undefined;
    // The last finished turn tells whether the agent is still in the same one.
    let turn = 0;
    // Every decision that waits. Interrupting would deny them all.
    const asks: number[] = [];
    for (const item of items ?? []) {
      if (item.kind === "turn") turn = item.id;
      if (item.kind === "ask" && item.status === "open") asks.push(item.id);
      const last = all.at(-1);
      if (item.kind === "tool" && keepsList(item)) continue;
      if (item.kind === "tool") {
        if (last && "tools" in last) last.tools.push(item);
        else all.push({ key: item.id, tools: [item] });
      } else if (item.kind === "ask" && (item.status === "open" || (item.what === "permission" && !item.answer?.message && item.status !== "gone" && decided.told.has(item.id)))) continue;
      else {
        const row = single(item);
        if (row.blank) continue;
        if (item.kind === "user" && (item.status === "sending" || item.status === "queued")) {
          pending.push(row);
          if (item.status === "queued") {
            waiting++;
            lastQueued = row;
          }
        } else all.push(row);
      }
    }
    return { rows: all.concat(pending), waiting, lastQueued, turn, asks, pendingCount: pending.length };
  });
  const { rows, waiting, lastQueued, turn, asks, pendingCount } = $derived(history);
  const asked = $derived(asks.join());
  const shown = $derived(rows.slice(-most));

  // Keep each unconfirmed message in its own group through sending, queueing
  // and failure. A failed message can split a range of 128 stored IDs.
  const groups = $derived.by(() => {
    const result: { page: number | string; start: number; rows: Row[] }[] = [];
    // Include the hidden part of the first range when finding its split.
    // Otherwise Show earlier messages can change a visible group's key.
    const first = rows.length - shown.length;
    let split = 0;
    for (let i = Math.max(0, first - 128); i < rows.length; i++) {
      const row = rows[i];
      const range = Math.floor((row.key - 1) / 128);
      let page: number | string = range;
      if ("item" in row && row.item.kind === "user" && row.item.status !== "read") {
        split = row.key;
        page = `message-${row.key}`;
      } else if (split > range * 128) {
        page = `after-${split}`;
      }
      if (i < first) continue;
      const last = result.at(-1);
      if (last?.page === page) last.rows.push(row);
      else result.push({ page, start: i - first, rows: [row] });
    }
    return result;
  });

  // Tell CSS about adjacent rows without a :has() search through another group.
  function kind(row: Row | undefined) {
    return row && ("tools" in row ? "tools" : row.item.kind);
  }

  let view: HTMLDivElement;
  let inner = $state<HTMLDivElement>();
  let end = $state(true);
  // Once the reader scrolls up, appending rows must not evict rows above them.
  // Keep the same number hidden, using any room left from Show earlier first.
  let previousCount = 0;
  $effect.pre(() => {
    const count = rows.length;
    if (!previousCount && count && place) {
      const first = rows.findIndex(row => row.key === place.first);
      if (first >= 0) most = Math.max(most, count - first);
    }
    if (previousCount && !end && count > previousCount && count > most) {
      most = count - Math.max(0, previousCount - most);
    }
    previousCount = count;
  });
  // Interrupt and send covers the whole queue, but sits on its last message. When a later message
  // joins, keyboard focus follows the button, in the turn where the user focused it and nowhere else.
  let interrupt = $state<HTMLButtonElement>();
  /** The interrupt button that last had focus, and what waited then. Kept until the user moves on, even if the button goes. */
  let held: { el: HTMLElement; key: number; turn: number; asked: string; followed?: boolean; released?: boolean } | undefined;
  const hold = (el: HTMLElement, followed = false) => (held = { el, key: lastQueued?.key ?? 0, turn, asked, followed });
  $effect.pre(() => {
    const next = lastQueued;
    untrack(() => {
      const from = held;
      if (!next || !from || from.el !== document.activeElement || next.key <= from.key) return;
      const box = from.el.getBoundingClientRect(), edge = view.getBoundingClientRect();
      const seen = box.bottom > edge.top && box.top < edge.bottom;
      void tick().then(() => {
        const waits = rows.some((r) => r.key === from.key && "item" in r && r.item.kind === "user" && r.item.status === "queued");
        // A decision, a stop on its way or a new turn gives the same key another meaning.
        if (!waits || asked || turn !== from.turn || thread.state !== "working" || thread.activity?.phase === "stopping") return;
        if (!interrupt || held !== from || from.el.isConnected || document.activeElement !== document.body) return;
        hold(interrupt, true);
        interrupt.focus({ preventScroll: true });
        // Keep it in sight, unless the reader had already scrolled away from it.
        if (seen) interrupt.scrollIntoView({ block: "nearest" });
      });
    });
  });
  // The user never chose the button that focus followed to, so a decision lets go of it.
  $effect.pre(() => {
    const now = asked; // Read first, so that every change runs this.
    if (!held?.followed || now === held.asked || held.el !== document.activeElement) return;
    held.released = true;
    held.el.blur();
  });
  function focusMoved(e: FocusEvent) {
    // Coming back to the window gives the same button focus again. That is not a new choice.
    if (held && e.target === held.el && !held.released) return;
    if (e.target === interrupt && interrupt) hold(interrupt);
    else held = undefined;
  }
  /** With the button gone or let go, Space was still meant for it and must not start a message. */
  function spare(e: KeyboardEvent) {
    if (e.key !== " " || e.ctrlKey || e.altKey || e.metaKey || !held || document.activeElement !== document.body) return;
    e.preventDefault();
    e.stopPropagation();
  }
  /** What waited when the mouse or finger went down on the button. */
  let pressed: string | undefined;
  function interruptNow(e: MouseEvent) {
    // A press that began before the decisions changed was meant for those before. Another client can answer one and
    // reveal the next. `detail` is 0 without a pointer.
    const seen = e.detail === 0 ? held?.asked : pressed;
    pressed = undefined;
    if (seen !== undefined && asked !== seen) {
      if (held) hold(held.el);
      return styr.say(asks.length ? "The agent now waits for your decision. Press again to interrupt and deny it." : "The agent no longer waits for your decision. Press again to interrupt it.");
    }
    // The server checks the same, since a change may still be on its way here.
    void styr.stop(thread.id, true, asks);
  }
  let top = 0;
  // Some engines round scrollTop to whole pixels. Carry the remaining
  // fraction through image loads and visits until the reader moves.
  let fraction = 0;
  function align(target: number) {
    view.scrollTop = Math.round(target);
    top = view.scrollTop;
    fraction = Math.abs(target - top) < 1 ? target - top : 0;
  }
  // A missing picture may temporarily shorten the thread and clamp scrollTop.
  // Keep the saved row until the reader moves, even at that temporary end.
  let restoring: HTMLElement | undefined;
  let followRequested = false;
  function restore(anchor: HTMLElement) {
    if (place) align(view.scrollTop + anchor.getBoundingClientRect().top - view.getBoundingClientRect().top - place.offset);
  }
  function scrolled() {
    if (!view) return;
    if (restoring && top === view.scrollTop) return;
    restoring = undefined;
    if (top !== view.scrollTop) fraction = 0;
    // Only the user moving up leaves the end; the view changing size under them does not.
    if (view.scrollHeight - view.scrollTop - view.clientHeight < 48) end = true;
    else if (view.scrollTop < top - 1) end = false;
    top = view.scrollTop;
  }
  /** `pages` up or down, or to an `edge`: -1 is the start and 1 the end. */
  export function scroll(pages: number, edge: number) {
    if (edge === 1) return toEnd();
    view.scrollTo({ top: edge ? 0 : view.scrollTop + pages * (view.clientHeight - 80), behavior: "instant" });
  }
  export function toEnd(smooth = false) {
    restoring = undefined;
    followRequested = !inner;
    styr.places.delete(thread.id);
    end = true;
    view?.scrollTo({ top: view.scrollHeight, behavior: smooth ? "smooth" : "instant" });
  }
  $effect(() => {
    if (!inner) return;
    // Both the text growing and the box shrinking, when a question opens under it, move the end.
    const watch = new ResizeObserver(() => end && view?.scrollTo({ top: view.scrollHeight, behavior: "instant" }));
    watch.observe(inner);
    watch.observe(view);
    return () => watch.disconnect();
  });
  // Images arrive after the row is mounted. Compensate only for size changes
  // above the current reading position, never by restoring an old scrollTop.
  function watchPictures(row: HTMLElement) {
    let previous: DOMRectReadOnly | undefined;
    const watch = new ResizeObserver(([{ contentRect }]) => {
      const before = previous;
      previous = contentRect;
      if (end || !row.isConnected) return;
      if (restoring?.isConnected && top === view.scrollTop) return restore(restoring);
      if (!before || before.width !== contentRect.width) return;
      const delta = contentRect.height - before.height;
      if (delta && row.getBoundingClientRect().top + before.height <= view.getBoundingClientRect().top) {
        align(view.scrollTop + delta + (top === view.scrollTop ? fraction : 0));
      }
    });
    watch.observe(row);
    return () => watch.disconnect();
  }
  // Opens where there is something to read: at the start of an answer nobody has seen, else where the user left it.
  $effect(() => {
    if (!inner) return;
    untrack(() => {
      const id = thread.id;
      if (styr.seek || followRequested) return;
      const mine = styr.fresh === id && [...inner!.querySelectorAll<HTMLElement>(".row.mine")].at(-1);
      if (mine) view.scrollTop = mine.offsetTop - view.offsetTop - 24;
      else if (place) {
        const anchor = inner!.querySelector<HTMLElement>(`[data-key="${place.key}"]`);
        if (anchor) {
          restoring = anchor;
          end = false;
          return restore(anchor);
        }
        align(place.top);
      } else return;
      top = view.scrollTop;
      end = view.scrollHeight - view.scrollTop - view.clientHeight < 48;
    });
  });
  let focused = $state(document.hasFocus());
  // Read means that its end has been on the screen, not that it was opened.
  $effect(() => {
    if (inner && end && focused && thread.unread) untrack(() => styr.seen());
  });
  $effect(() => {
    const words = styr.seek;
    if (!inner || !words) return;
    untrack(() => seek(words));
    styr.seek = "";
  });
  /** Goes to the newest place with these words, and marks them. */
  function seek(words: string) {
    const at = rows.findLastIndex((r) => {
      if (!("item" in r) || (r.item.kind !== "user" && r.item.kind !== "text")) return false;
      const small = r.item.text.toLowerCase();
      return small.includes(words) || (r.item.kind === "text" && unmarked(small).includes(words));
    });
    if (at < 0) return;
    restoring = undefined;
    most = Math.max(most, rows.length - at + 10);
    void tick().then(() => {
      const row = inner?.querySelector<HTMLElement>(`[data-key="${rows[at].key}"]`);
      if (!row) return;
      const walk = document.createTreeWalker(row, NodeFilter.SHOW_TEXT);
      const hits: Range[] = [];
      // Bold and code split a line into several nodes, and the words can go across them.
      const lines: { box: Element | null; nodes: Text[] }[] = [];
      while (walk.nextNode()) {
        const node = walk.currentNode as Text;
        const box = node.parentElement!.closest("p, li, pre, td, th, h1, h2, h3, h4, h5, h6");
        const last = lines.at(-1);
        if (last && last.box === box) last.nodes.push(node);
        else lines.push({ box, nodes: [node] });
      }
      for (const { nodes } of lines) {
        const from = nodes.map((n) => n.data).join("").toLowerCase().indexOf(words);
        if (from < 0) continue;
        const range = new Range();
        let before = 0;
        for (const node of nodes) {
          const [start, stop] = [from - before, from + words.length - before];
          if (start >= 0 && start < node.length) range.setStart(node, start);
          if (stop > 0 && stop <= node.length) range.setEnd(node, stop);
          before += node.length;
        }
        hits.push(range);
      }
      const box = (hits[0] ?? row).getBoundingClientRect();
      end = false;
      view.scrollTop += box.top - view.getBoundingClientRect().top - view.clientHeight / 3;
      fraction = 0;
      top = view.scrollTop;
      end = view.scrollHeight - top - view.clientHeight < 48;
      // Older browsers have no highlights; the place is still right.
      CSS.highlights?.set("hit", new Highlight(...hits));
      setTimeout(() => CSS.highlights?.delete("hit"), 4000);
    });
  }
  // Only measure on departure. A pixel count alone includes images that
  // may still be loading when the same thread is opened again.
  function rememberPlace() {
    if (!inner || !shown.length) return;
    // The scroll event waits for the next frame, so a move just before leaving may not have arrived.
    scrolled();
    // Missing pictures may hold the row off its place. Until the reader moves, the saved place still stands.
    if (restoring?.isConnected) return;
    if (end) {
      styr.places.delete(thread.id);
      return;
    }
    const edge = view.getBoundingClientRect().top;
    const nodes = inner.querySelectorAll<HTMLElement>(".page > .row");
    let low = 0, high = nodes.length;
    while (low < high) {
      const mid = (low + high) >> 1;
      if (nodes[mid].getBoundingClientRect().bottom <= edge) low = mid + 1;
      else high = mid;
    }
    const anchor = nodes[low] ?? nodes[nodes.length - 1];
    if (!anchor) return;
    styr.places.set(thread.id, {
      first: Number(nodes[0].dataset.key), key: Number(anchor.dataset.key),
      offset: anchor.getBoundingClientRect().top - edge - (top === view.scrollTop ? fraction : 0),
      top: view.scrollTop, most,
    });
  }
  async function older() {
    restoring = undefined;
    const before = view.scrollHeight - view.scrollTop;
    most += 200;
    await tick();
    if (view) view.scrollTop = view.scrollHeight - before;
  }

  let now = $state(Date.now());
  onMount(() => {
    const beat = setInterval(() => (now = Date.now()), 30_000);
    styr.rememberPlace = rememberPlace;
    return () => {
      clearInterval(beat);
      if (styr.rememberPlace === rememberPlace) styr.rememberPlace = undefined;
    };
  });
  let copied = $state(0);
  async function copy(row: number) {
    // What it said last, as it looks: not its remarks on the way, and no marks for bold and code.
    const start = rows.findLastIndex((r, i) => i < row && !("item" in r && r.item.kind === "text"));
    const text = rows.slice(start + 1, row).map((r) => inner?.querySelector<HTMLElement>(`[data-key="${r.key}"]`)?.innerText.trim() ?? "");
    await navigator.clipboard.writeText(text.join("\n\n"));
    copied = rows[row].key;
    setTimeout(() => (copied = 0), 1400);
  }
  /** Written while the thread waits for the usage limit. */
  const later = (m: UserItem) => !!thread.limit?.wait && m.status === "failed" && thread.limit.held.includes(m.uuid);
  let reviewing = $state.raw<UserItem | null>(null);
  const receipts = {
    sending: "Sending", queued: "Waiting", failed: "Unread by agent",
    uncertain: "Delivery uncertain. The agent may already have read this message. Check the work before sending again.",
  } as Record<string, string>;
</script>

<svelte:window onfocus={() => (focused = true)} onblur={() => (focused = false)} onfocusin={focusMoved} onkeydowncapture={spare}
  onclick={() => held && held.el !== document.activeElement && (held = undefined)} />

<div class="view" bind:this={view} onscroll={scrolled}>
  {#if !items}
    {#if !styr.historyIssue[thread.id]}<p class="loading">Loading thread</p>{/if}
  {:else}
    <div class="inner" bind:this={inner}>
      {#if rows.length > shown.length}<div class="older"><button class="btn quiet" onclick={older}>Show earlier messages</button></div>{/if}
      {#each groups as group (group.page)}
        <div class="page" data-last={kind(group.rows.at(-1))} data-next={kind(shown[group.start + group.rows.length])}>
          {#each group.rows as row, offset (row.key)}
            {const i = $derived(group.start + offset)}
            {#if "tools" in row}
              <div class="row tools" data-key={row.key} {@attach row.tools.some(t => t.images?.length) && watchPictures}><Tools items={row.tools} leave={decided.beside} {waited} live={thread.state !== "idle" && i === shown.length - pendingCount - 1 && row.tools.some((t) => t.status === "running" || thread.state === "working")} /></div>
            {:else if row.item.kind === "user"}
              {const m = $derived(row.item)}
              <div class="row mine" data-key={row.key} {@attach m.images?.length && watchPictures}>
                {#if receipts[m.status]}
                  <Mine text={m.text} images={m.images}>{#snippet receipt()}
                    {#if m.status !== "queued"}<span>{later(m) ? "Will be sent when the usage limit opens" : receipts[m.status]}</span>{:else if row === lastQueued}<span>{waiting > 1 ? `${waiting} messages queued` : "Queued"} until the current step ends</span>{/if}
                    {#if m.status === "queued" && row === lastQueued}<button class="interrupt" bind:this={interrupt} onkeydown={(e) => e.repeat && e.key === "Enter" && e.preventDefault()} onpointerdown={() => (pressed = asked)} onclick={interruptNow} title="Interrupt the current step so the agent can read this now">Interrupt and send</button>{/if}
                    {#if m.status === "failed" && !later(m)}<button onclick={() => styr.again(thread.id, m.uuid)}>Send now</button>{/if}
                    {#if styr.unchecked[m.uuid]}<button onclick={() => styr.again(thread.id, m.uuid, m.status === "uncertain", true)}>I closed it, send</button>{/if}
                    {#if m.status === "uncertain" && reviewing === m}
                      <button onclick={() => reviewing = null}>Cancel retry</button>
                      <button onclick={() => { reviewing = null; void styr.again(thread.id, m.uuid, true); }}>Send again anyway</button>
                    {:else}
                      {#if m.status === "uncertain"}<button onclick={() => reviewing = m}>Review retry</button>{/if}
                      {#if m.status !== "sending"}<button onclick={() => ontakeback(m)}>{m.status === "uncertain" ? "Move to draft" : "Take back"}</button>{/if}
                    {/if}{/snippet}</Mine>
                {:else if marks.has(m.id)}<Mine text={m.text} images={m.images}>{#snippet receipt()}<UndoHere {thread} mark={marks.get(m.id)!} words={m.text} />{/snippet}</Mine>
                {:else}<Mine text={m.text} images={m.images} />{/if}
              </div>
            {:else if row.item.kind === "text"}
              <div class="row answer" data-key={row.key}>
                {const next = $derived(shown[i + 1])}
                {#if next && "item" in next && next.item.kind === "turn" && next.item.result === "done"}
                  <div class="result"><Icon name="check" />Result</div>
                {:else}
                  <div class="author">Agent</div>
                {/if}
                <Reply text={row.item.text} done={row.item.done} /></div>
            {:else if row.item.kind === "ask"}
              <div class="row" data-key={row.key}><Answered ask={row.item} alone={!decided.told.has(row.item.id)} /></div>
            {:else if row.item.kind === "note"}
              {const back = $derived(styr.undo.after(thread.id, row.item.id))}
              <p class="row note" data-key={row.key}>{row.item.text}{#if back}{" "}<button disabled={thread.state === "working" || thread.state === "needs_you"} onclick={() => styr.undo.look(thread.id, back, null)}>Undo this</button>{/if}</p>
            {:else}
              {const t = $derived(row.item)}
              <div class="row turn" data-key={row.key}>
                {#if t.error}<div class="error">{#if plain(t.error)}<p>{plain(t.error)}</p><details><summary>Show error</summary>{t.error}</details>{:else}<p>{t.error}</p>{/if}</div>{/if}
                <span>{t.result === "done" ? "Done" : t.result === "stopped" ? "You stopped the agent" : t.result === "interrupted" ? "Stopped to read your message" : "Interrupted"}{t.ms > 1000 && t.result !== "interrupted" ? ` after ${took(t.ms)}` : ""}</span><span>·</span><span>{ago(t.ts, now)}</span>
                {#if t.result === "done"}<button onclick={() => copy(rows.indexOf(row))} aria-label="Copy reply" title="Copy reply"><Icon name={copied === row.key ? "check" : "copy"} size={14} /></button>{/if}
                {#if t.result === "failed" && !thread.limit && i === shown.length - 1}<button class="again" onclick={() => styr.send(thread.id, GO_ON, [])}>Try again</button>{/if}
              </div>
            {/if}
          {/each}
        </div>
      {/each}
      {#each out as o (o.uuid)}
        <div class="row mine">
          <Mine text={o.text} sources={o.images.map((p) => `data:${p.media};base64,${p.data}`)}>
            {#snippet receipt()}
              {#if o.error}
                {#if o.takenBack}
                  <span class="bad">{o.error}</span>
                  <button onclick={() => styr.resend(thread.id, o.uuid)}>Send again</button>
                {:else}
                  <span class="bad">Delivery unconfirmed. {o.error}</span>
                  {#if styr.unchecked[o.uuid]}<button onclick={() => styr.deliver(thread.id, o.uuid, true)}>I closed it, send</button>{/if}
                  <button onclick={() => styr.deliver(thread.id, o.uuid)}>Try again</button>
                {/if}
                <button onclick={() => styr.forget(thread.id, o.uuid)}>Remove</button>
              {:else}<span>Sending</span>{/if}
            {/snippet}
          </Mine>
        </div>
      {/each}
    </div>
  {/if}
</div>
{#if !end}<button class="to-end" onclick={() => toEnd(true)} aria-label="Jump to bottom" title="Jump to bottom (Ctrl+End)"><Icon name="down" />{thread.state === "working" ? "Writing more" : thread.unread ? "New reply · Jump to bottom" : "Jump to bottom"}</button>{/if}

<style>
  .view { min-height: 0; overflow-y: auto; overflow-anchor: none; scrollbar-gutter: auto; }
  .inner { max-width: calc(var(--column) + 48px); margin: 0 auto; padding: 24px 24px 20px; }
  .loading { padding: 32px; text-align: center; color: var(--muted); animation: late 0.4s 0.3s both; }
  @keyframes late { from { opacity: 0; } }
  .older { display: flex; justify-content: center; padding-bottom: 16px; }
  /* A paint layer of its own. A new word makes the browser go through every row in its layer. */
  .page { isolation: isolate; }
  .row { margin-top: 20px; }
  .author { display: none; }
  .page[data-last="user"] + .page > .answer:first-child .author,
  .mine + .answer .author, .page:first-child > .answer:first-child .author { display: block; font-size: 13px; font-weight: 500; color: var(--muted); margin-bottom: 4px; }
  .page:first-child > .row:first-child, .inner > .row:first-child { margin-top: 0; }
  .tools { margin-top: 8px; }
  .page[data-last="tools"] + .row,
  .page[data-last="tools"] + .page > .row:first-child,
  .tools + .row { margin-top: 20px; }
  .page[data-next="tools"] > .answer:last-child,
  .answer:has(+ .tools) { color: var(--text-2); }
  .result { display: flex; gap: 8px; align-items: center; margin-bottom: 12px; color: var(--text-2); font-size: 14px; font-weight: 550; }
  .result :global(svg) { color: var(--green); }
  .result::after { content: ""; flex: 1; height: 1px; background: var(--line); }
  .page[data-last="user"] + .page > .answer:first-child .result,
  .mine + .answer .result { display: none; }
  .mine { margin-top: 32px; }
  .mine button { color: var(--text-2); font-weight: 500; background: var(--surface); padding: 4px 8px; border-radius: var(--r-s); }
  .mine button:hover { color: var(--text); }
  .mine .interrupt { scroll-margin: 8px; }
  .bad { color: var(--red); }
  .note { color: var(--muted); font-size: 13px; overflow-wrap: anywhere; display: -webkit-box; -webkit-line-clamp: 3; line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
  .note button { color: var(--text-2); font-weight: 500; }
  .note button:hover:not(:disabled) { color: var(--text); text-decoration: underline; }
  .turn { display: flex; flex-wrap: wrap; align-items: center; gap: 4px 8px; min-height: 24px; margin-top: 12px; font-size: 13px; color: var(--muted); }
  .turn button { display: grid; place-items: center; min-width: 24px; height: 24px; border-radius: 4px; }
  .turn button:hover { background: var(--hover); color: var(--text); }
  .turn .again { padding: 0 8px; color: var(--text); font-weight: 500; background: var(--raised); }
  .error { width: 100%; padding: 12px 16px; border-radius: var(--r-m); background: var(--red-bg); color: var(--text); font-size: 13px; white-space: pre-wrap; overflow-wrap: anywhere; }
  details { margin-top: 4px; color: var(--muted); }
  summary { width: fit-content; cursor: pointer; }
  summary:hover { color: var(--text); }
  .to-end { position: absolute; left: 50%; bottom: 12px; translate: -50%; display: flex; align-items: center; gap: 6px; height: 32px; padding: 0 12px 0 8px; border-radius: 16px; font-size: 13px; background: var(--raised); border: 1px solid var(--line-strong); color: var(--text-2); }
  .to-end:hover { background: var(--hover); color: var(--text); }
  @media (max-height: 640px) {
    .inner { max-width: calc(var(--column) + 32px); padding: 12px 16px; }
    .row { margin-top: 8px; }
    .answer .author { margin-bottom: 0; }
  }
</style>
