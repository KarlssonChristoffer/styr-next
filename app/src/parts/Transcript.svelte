<!-- What has been said and done in a thread. Follows the end while the user is there, and stays put when they read. -->
<script lang="ts">
  import { onMount, tick, untrack } from "svelte";
  import { styr } from "../lib/styr.svelte";
  import type { Item, Thread, ToolItem, UserItem } from "../lib/types";
  import { fold, type Row as Said } from "../lib/find";
  import { found } from "../lib/found.svelte";
  import { firstBelow, marks } from "../lib/marks";
  import { keepsList } from "../lib/steps";
  import { ago, decisions, GO_ON, plain, took, unmarked, waits } from "../lib/words";
  import Answered from "./Answered.svelte";
  import Icon from "./Icon.svelte";
  import Mine from "./Mine.svelte";
  import Reply from "./Reply.svelte";
  import Tools from "./Tools.svelte";

  let { thread, ontakeback }: { thread: Thread; ontakeback: (message: UserItem) => void } = $props();
  const items = $derived(styr.talks[thread.id]?.items);
  const out = $derived(styr.outbox[thread.id] ?? []);

  type Row = { key: number; item: Exclude<Item, ToolItem> } | { key: number; tools: ToolItem[] };
  /** How many rows a long thread shows before asking for more. */
  const place = untrack(() => styr.places.get(thread.id));
  let most = $state(place?.most ?? 120);
  /** Where the drawn rows end, when a search has gone to an earlier part. Otherwise they reach the newest. */
  let until = $state(place?.until);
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
  const first = $derived(Math.max(0, (until ?? rows.length) - most));
  const shown = $derived(rows.slice(first, until));

  // Keep each unconfirmed message in its own group through sending, queueing
  // and failure. A failed message can split a range of 128 stored IDs.
  const groups = $derived.by(() => {
    const result: { page: number | string; start: number; rows: Row[] }[] = [];
    // Include the hidden part of the first range when finding its split.
    // Otherwise Show earlier messages can change a visible group's key.
    let split = 0;
    for (let i = Math.max(0, first - 128); i < first + shown.length; i++) {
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
      const from = rows.findIndex(row => row.key === place.first);
      if (from >= 0) most = Math.max(most, (until ?? count) - from);
    }
    // Rows after the range can go away. With none left it reaches the newest again, from the same first row.
    if (count && until && until >= count) [most, until] = [most - (until - count), undefined];
    if (previousCount && !end && !until && count > previousCount && count > most) {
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
    below = !!until || view.scrollHeight - view.scrollTop - view.clientHeight >= 48;
    if (!below && !quiet) end = true;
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
    quiet = false;
    if (until) {
      [until, most, smooth] = [undefined, 120, false];
      void tick().then(() => end && view?.scrollTo({ top: view.scrollHeight, behavior: "instant" }));
    }
    view?.scrollTo({ top: view.scrollHeight, behavior: smooth ? "smooth" : "instant" });
  }
  $effect(() => {
    if (!inner) return;
    // Both the text growing and the box shrinking, when a question opens under it, move the end.
    const watch = new ResizeObserver(() => {
      if (end) view?.scrollTo({ top: view.scrollHeight, behavior: "instant" });
      else if (view) below = !!until || view.scrollHeight - view.scrollTop - view.clientHeight >= 48;
    });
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
  /** Where the thread opened, or nothing at the end. For a find box that was there before the text. */
  let landed: typeof place;
  // Opens where there is something to read: at the start of an answer nobody has seen, else where the user left it.
  $effect(() => {
    if (!inner) return;
    untrack(() => {
      const id = thread.id;
      if (styr.seek || followRequested) return;
      // A search may have left the thread at an old part, without the new reply. It stays unread there.
      const mine = styr.fresh === id && !until && [...inner!.querySelectorAll<HTMLElement>(".row.mine")].at(-1);
      if (mine) view.scrollTop = mine.offsetTop - view.offsetTop - 24;
      else if (place) {
        const anchor = inner!.querySelector<HTMLElement>(`[data-key="${place.key}"]`);
        if (anchor) {
          restoring = anchor;
          end = false;
          landed = place;
          return restore(anchor);
        }
        align(place.top);
      } else if (quiet) view.scrollTop = view.scrollHeight; // The find box opened before there was anything to show.
      else return;
      top = view.scrollTop;
      const last = view.scrollHeight - top - view.clientHeight < 48;
      end = last && !quiet;
      landed = last ? undefined : reading();
    });
  });
  let focused = $state(document.hasFocus());
  // Read means that its end has been on the screen, not that it was opened.
  $effect(() => {
    if (inner && end && !until && focused && thread.unread) untrack(() => styr.seen());
  });
  $effect(() => {
    const words = styr.seek;
    if (!inner || !words) return;
    untrack(() => void seek(words));
    styr.seek = "";
  });
  /** Goes to the newest place with these words, and marks them. */
  async function seek(words: string) {
    const row = rows.findLast((r) => {
      if (!("item" in r) || (r.item.kind !== "user" && r.item.kind !== "text")) return false;
      const small = r.item.text.toLowerCase();
      return small.includes(words) || (r.item.kind === "text" && unmarked(small).includes(words));
    });
    if (!row) return;
    found.id = row.key;
    const el = await draw(row.key);
    if (!el) return;
    const hits = marks(el, fold(words));
    bring(hits[0] ?? el, true);
    end = !until && view.scrollHeight - top - view.clientHeight < 48;
    // Older browsers have no highlights; the place is still right.
    CSS.highlights?.set("hit", new Highlight(...hits));
    setTimeout(() => CSS.highlights?.delete("hit"), 4000);
  }
  /** Everything the find box looks through, in the order it is read, and where that shows. */
  export function searched() {
    const sending: Said[] = out.map((o) => ({ key: o.uuid, item: { id: o.uuid, kind: "user", text: o.text } as unknown as Single }));
    return { rows: [...rows, ...sending], told: decided.told, view };
  }
  /** Draws a row with some of those around it. A long thread is never drawn whole to show one place in it. `calm` as in `still`. */
  export async function draw(key: Said["key"], calm = false): Promise<HTMLElement | null> {
    restoring = undefined;
    if (calm) [quiet, end] = [true, false];
    const at = rows.findIndex((r) => r.key === key);
    if (at < 0 ? until : at < first || at >= first + shown.length) {
      end = false;
      until = at >= 0 && at + 60 < rows.length ? at + 60 : undefined;
      most = at < 0 ? 120 : Math.max(120, (until ?? rows.length) - at + 60);
    }
    await tick();
    return inner?.querySelector<HTMLElement>(`.row[data-key="${key}"]`) ?? null;
  }
  /** Scrolls to a place that is drawn. One already in sight stays where it is, unless `always`. */
  export function bring(to: Range | HTMLElement, always = false) {
    // Long output and wide tables scroll on their own.
    for (let el = to instanceof Range ? to.startContainer.parentElement : null; el && el !== view; el = el.parentElement) {
      if (!/auto|scroll/.test(getComputedStyle(el).overflow)) continue;
      const [a, b] = [to.getBoundingClientRect(), el.getBoundingClientRect()];
      if (a.top < b.top || a.bottom > b.bottom) el.scrollTop += a.top - b.top - el.clientHeight / 3;
      if (a.left < b.left || a.right > b.right) el.scrollLeft += a.left - b.left - el.clientWidth / 3;
    }
    const [a, b] = [to.getBoundingClientRect(), view.getBoundingClientRect()];
    // The button that jumps to the bottom covers the last lines.
    const [over, under] = [Math.min(24, view.clientHeight / 6), Math.min(56, view.clientHeight / 4)];
    if (always || a.top < b.top + over || a.bottom > b.bottom - under) align(view.scrollTop + a.top - b.top - view.clientHeight / 3);
    // In a low, narrow window the whole chat scrolls, and can have taken this out of sight.
    view.parentElement?.scrollIntoView({ block: "nearest" });
  }
  /** While the find box is open nothing but the user moves the text, not even at the end. `below` says that there is more. */
  let quiet = $state(false);
  let below = $state(false);
  /** What the focused button was chosen for. The returned function says that it still is, once focus is given back. */
  export function chosen() {
    const was = held;
    return () => void (held = was);
  }
  /** Keeps the text still until the returned function goes `back` to where the reader is now, or stays. */
  export function still() {
    scrolled();
    const loading = !inner;
    const start = end ? undefined : reading();
    const part = fraction;
    const page = view.closest("main"), down = page?.scrollTop ?? 0;
    /** The box takes its height from the top of the text. What can be read stays on its line. */
    const steady = async (change: () => void) => {
      const edge = view.getBoundingClientRect().top;
      change();
      await tick();
      if (view) align(view.scrollTop + view.getBoundingClientRect().top - edge);
    };
    void steady(() => { quiet = true; end = false; });
    return async (back: boolean) => {
      if (!back) {
        await steady(() => (quiet = false));
        if (view) scrolled();
        return;
      }
      quiet = false;
      // Not read yet. It opens as if there had been no box.
      if (!inner) return void (end = true);
      const from = loading ? landed : start;
      if (page) void tick().then(() => (page.scrollTop = down));
      if (!from) return toEnd();
      end = false; // Jump to bottom may have been used meanwhile.
      until = from.until;
      const first = rows.findIndex((r) => r.key === from.first);
      most = first < 0 ? from.most : Math.max(from.most, (until ?? rows.length) - first);
      await tick();
      const row = inner?.querySelector(`.row[data-key="${from.key}"]`);
      if (row) align(view.scrollTop + row.getBoundingClientRect().top - view.getBoundingClientRect().top - from.offset);
      // `align` goes to whole pixels. The place itself can be between two.
      if (Math.abs(view.scrollTop - from.top) < 1) [view.scrollTop, top, fraction] = [from.top, from.top, part];
    };
  }
  /** The first row in sight and where it is, or nothing when none is drawn. */
  function reading() {
    if (!inner) return;
    const edge = view.getBoundingClientRect().top;
    const nodes = inner.querySelectorAll<HTMLElement>(".page > .row");
    const anchor = nodes[Math.min(firstBelow(nodes, edge), nodes.length - 1)];
    if (!anchor) return;
    return {
      first: Number(nodes[0].dataset.key), key: Number(anchor.dataset.key),
      offset: anchor.getBoundingClientRect().top - edge - (top === view.scrollTop ? fraction : 0),
      top: view.scrollTop, most, until,
    };
  }
  // Only measure on departure. A pixel count alone includes images that
  // may still be loading when the same thread is opened again.
  function rememberPlace() {
    if (!inner || !shown.length) return;
    quiet = false;
    // The scroll event waits for the next frame, so a move just before leaving may not have arrived.
    scrolled();
    // Missing pictures may hold the row off its place. Until the reader moves, the saved place still stands.
    if (restoring?.isConnected) return;
    if (end) {
      styr.places.delete(thread.id);
      return;
    }
    const now = reading();
    if (now) styr.places.set(thread.id, now);
  }
  async function older() {
    restoring = undefined;
    const before = view.scrollHeight - view.scrollTop;
    most += 200;
    await tick();
    if (view) view.scrollTop = view.scrollHeight - before;
  }

  /** The start stays, so nothing in sight moves. */
  function later() {
    const [from, to] = [first, until! + 200];
    until = to < rows.length ? to : undefined;
    most = Math.min(to, rows.length) - from;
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
      {#if first > 0}<div class="older"><button class="btn quiet" onclick={older}>Show earlier messages</button></div>{/if}
      {#each groups as group (group.page)}
        <div class="page" data-last={kind(group.rows.at(-1))} data-next={kind(rows[first + group.start + group.rows.length])}>
          {#each group.rows as row, offset (row.key)}
            {const i = $derived(group.start + offset)}
            {#if "tools" in row}
              <div class="row tools" data-key={row.key} {@attach row.tools.some(t => t.images?.length) && watchPictures}><Tools items={row.tools} leave={decided.beside} {waited} live={thread.state !== "idle" && first + i === rows.length - pendingCount - 1 && row.tools.some((t) => t.status === "running" || thread.state === "working")} /></div>
            {:else if row.item.kind === "user"}
              {const m = $derived(row.item)}
              <div class="row mine" data-key={row.key} {@attach m.images?.length && watchPictures}>
                {#if receipts[m.status]}
                  <Mine text={m.text} images={m.images} whole={found.id === m.id}>{#snippet receipt()}
                    {#if m.status !== "queued"}<span>{receipts[m.status]}</span>{:else if row === lastQueued}<span>{waiting > 1 ? `${waiting} messages queued` : "Queued"} until the current step ends</span>{/if}
                    {#if m.status === "queued" && row === lastQueued}<button class="interrupt" bind:this={interrupt} onkeydown={(e) => e.repeat && e.key === "Enter" && e.preventDefault()} onpointerdown={() => (pressed = asked)} onclick={interruptNow} title="Interrupt the current step so the agent can read this now">Interrupt and send</button>{/if}
                    {#if m.status === "failed"}<button onclick={() => styr.again(thread.id, m.uuid)}>Send now</button>{/if}
                    {#if m.status === "uncertain" && reviewing === m}
                      <button onclick={() => reviewing = null}>Cancel retry</button>
                      <button onclick={() => { reviewing = null; void styr.again(thread.id, m.uuid, true); }}>Send again anyway</button>
                    {:else}
                      {#if m.status === "uncertain"}<button onclick={() => reviewing = m}>Review retry</button>{/if}
                      {#if m.status !== "sending"}<button onclick={() => ontakeback(m)}>{m.status === "uncertain" ? "Move to draft" : "Take back"}</button>{/if}
                    {/if}{/snippet}</Mine>
                {:else}<Mine text={m.text} images={m.images} whole={found.id === m.id} />{/if}
              </div>
            {:else if row.item.kind === "text"}
              <div class="row answer" data-key={row.key}>
                {const next = $derived(rows[first + i + 1])}
                {#if next && "item" in next && next.item.kind === "turn" && next.item.result === "done"}
                  <div class="result"><Icon name="check" />Result</div>
                {:else}
                  <div class="author">Agent</div>
                {/if}
                <Reply text={row.item.text} done={row.item.done} /></div>
            {:else if row.item.kind === "ask"}
              <div class="row" data-key={row.key}><Answered ask={row.item} alone={!decided.told.has(row.item.id)} /></div>
            {:else if row.item.kind === "note"}
              <p class={["row note", { whole: found.id === row.key }]} data-find data-key={row.key}>{row.item.text}</p>
            {:else}
              {const t = $derived(row.item)}
              <div class="row turn" data-key={row.key}>
                {#if t.error}<div class="error">{#if plain(t.error)}<p data-find>{plain(t.error)}</p><details open={found.id === t.id}><summary>Show error</summary><span data-find>{t.error}</span></details>{:else}<p data-find>{t.error}</p>{/if}</div>{/if}
                <span>{t.result === "done" ? "Done" : t.result === "stopped" ? "You stopped the agent" : t.result === "interrupted" ? "Stopped to read your message" : "Interrupted"}{t.ms > 1000 && t.result !== "interrupted" ? ` after ${took(t.ms)}` : ""}</span><span>·</span><span>{ago(t.ts, now)}</span>
                {#if t.result === "done"}<button onclick={() => copy(rows.indexOf(row))} aria-label="Copy reply" title="Copy reply"><Icon name={copied === row.key ? "check" : "copy"} size={14} /></button>{/if}
                {#if t.result === "failed" && first + i === rows.length - 1}<button class="again" onclick={() => styr.send(thread.id, GO_ON, [])}>Try again</button>{/if}
              </div>
            {/if}
          {/each}
        </div>
      {/each}
      {#if until}<div class="older later"><button class="btn quiet" onclick={later}>Show later messages</button></div>
      {:else}{#each out as o (o.uuid)}
        <div class="row mine" data-key={o.uuid}>
          <Mine text={o.text} whole={found.id === o.uuid} sources={o.images.map((p) => `data:${p.media};base64,${p.data}`)}>
            {#snippet receipt()}
              {#if o.error}
                {#if o.takenBack}
                  <span class="bad">{o.error}</span>
                  <button onclick={() => styr.resend(thread.id, o.uuid)}>Send again</button>
                {:else}
                  <span class="bad">Delivery unconfirmed. {o.error}</span>
                  <button onclick={() => styr.deliver(thread.id, o.uuid)}>Try again</button>
                {/if}
                <button onclick={() => styr.forget(thread.id, o.uuid)}>Remove</button>
              {:else}<span>Sending</span>{/if}
            {/snippet}
          </Mine>
        </div>
      {/each}{/if}
    </div>
  {/if}
</div>
{#if !end && (below || !quiet)}<button class="to-end" onclick={() => toEnd(true)} aria-label="Jump to bottom" title="Jump to bottom (Ctrl+End)"><Icon name="down" />{thread.state === "working" ? "Writing more" : thread.unread ? "New reply · Jump to bottom" : "Jump to bottom"}</button>{/if}

<style>
  .view { min-height: 0; overflow-y: auto; overflow-anchor: none; scrollbar-gutter: auto; }
  .inner { max-width: calc(var(--column) + 48px); margin: 0 auto; padding: 24px 24px 20px; }
  .loading { padding: 32px; text-align: center; color: var(--muted); animation: late 0.4s 0.3s both; }
  @keyframes late { from { opacity: 0; } }
  .older { display: flex; justify-content: center; padding-bottom: 16px; }
  .later { padding: 16px 0 40px; }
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
  .note.whole { display: block; overflow: visible; }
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
