import { onDestroy, tick, untrack } from "svelte";
import { around, Finder, fold, places, shown, type Hit, type Row } from "./find";
import { found } from "./found.svelte";
import { firstBelow, marks } from "./marks";
import { styr } from "./styr.svelte";
import type { Thread } from "./types";

/** What finding needs from whatever shows the thread. */
export interface Page {
  searched(): { rows: Row[]; told: Set<number>; view: HTMLElement };
  draw(key: Row["key"], calm?: boolean): Promise<HTMLElement | null>;
  bring(to: Range | HTMLElement, always?: boolean): void;
  still(): (back: boolean) => Promise<void>;
  chosen(): () => void;
}

/**
 * Finding words in the open thread, without how it looks. Call it while a component starts. The box that shows it must
 * be a `dialog` with the field in it, so that the message box and the questions leave its keys alone.
 */
export function finding(thread: () => Thread, page: () => Page, focusComposer: () => void) {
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
    const { rows, told } = page().searched();
    const work = finder.look(rows, words, thread().cwd, told, from.at);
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
    void [styr.talks[thread().id]?.rev, styr.outbox[thread().id]?.length];
    if (open && words) untrack(() => void recount());
  });

  const offsets = (h: Hit) => {
    const text = shown(h.item, thread().cwd, !page().searched().told.has(h.item.id));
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
    const row = await page().draw(hit.row, true);
    if (!open || here?.hit !== hit || !row) return;
    page().bring(paint() ?? row);
  }

  /** Marks the matches in sight, and returns the one the user is at if it is drawn. */
  function paint(): Range | undefined {
    const { view } = page().searched();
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
    const { view } = untrack(() => page().searched());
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
  /** Makes focus given back count as never gone, and not as a new choice. */
  let asBefore: (() => void) | undefined;
  let release: ((back: boolean) => Promise<void>) | undefined;
  const box = () => field?.closest("dialog");
  async function show() {
    const listing = styr.listing;
    if (listing) styr.show(false);
    // Asked for again from somewhere else: that is where the user is now, and where focus goes back to.
    const focused = document.activeElement;
    if (!open || (focused !== document.body && !box()?.contains(focused))) {
      before = listing ? null : focused;
      asBefore = page().chosen();
    }
    if (!open) {
      const { rows, view } = page().searched();
      const drawn = view.querySelectorAll<HTMLElement>(".row[data-key]");
      const top = drawn[firstBelow(drawn, view.getBoundingClientRect().top)]?.dataset.key;
      from = { at: 0, offset: 0 };
      for (const r of rows) {
        if (String(r.key) === top) break;
        from.at += "tools" in r ? r.tools.length : 1;
      }
      release = page().still();
      open = true;
      if (words) asked = search(false);
    }
    await tick();
    field?.focus();
    field?.select();
  }
  /** `back` returns to where the user was. Otherwise the match stays in sight, and open. `by` is the click that did it, if any. */
  function close(back: boolean, by?: MouseEvent) {
    // Focus the user has moved out of the box stays there. Giving it to a button could make the next Enter allow a command.
    const mine = document.activeElement === document.body || box()?.contains(document.activeElement);
    if (back) found.id = 0;
    open = false;
    closed = performance.now();
    spot = by?.detail ? { x: by.clientX, y: by.clientY } : undefined;
    stale = false;
    turn++;
    [here, told, counting] = [undefined, "", false];
    void release?.(back);
    if (!mine) return;
    asBefore?.();
    if (before instanceof HTMLElement && before !== document.body && before.isConnected && !before.matches(":disabled")) before.focus({ preventScroll: true });
    else if (before !== document.body) focusComposer();
  }
  onDestroy(() => {
    turn++;
    open = false;
  });

  const mac = /^Mac/.test(navigator.platform);
  function enter(e: KeyboardEvent) {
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
  // The key that closed the box may still be held, or come twice. It must not go on to stop the agent, as in App.svelte.
  let closed = -Infinity;
  let holding = false;
  /** Where the box was closed with a press, until another press begins. In a low window something else is under it then. */
  let spot: { x: number; y: number } | undefined;
  let stale = false;
  /** The rest of a double click on Close is not meant for what the box gave way to. For both the press and its click. */
  function again(e: MouseEvent) {
    if (e.type === "mousedown") {
      stale = !!spot && Math.hypot(e.clientX - spot.x, e.clientY - spot.y) <= 40 && (e.detail > 1 || e.timeStamp - closed < 400);
      if (!stale) spot = undefined;
    }
    if (!stale || !e.detail) return;
    e.preventDefault();
    e.stopImmediatePropagation();
  }
  function guard(e: KeyboardEvent) {
    if (!e.repeat) holding = false;
    if (styr.listing || e.isComposing) return;
    // Space presses a button too, but in a text it is a letter.
    const acts = e.key === "Enter" || e.key === "Escape" || (e.key === " " && !(e.target as Element).closest("input, textarea"));
    if (!open && ((holding && (acts || e.key === " ")) || (acts && e.timeStamp - closed < 400))) {
      e.preventDefault();
      return e.stopImmediatePropagation();
    }
    if (e.key !== "Escape") {
      holding = open;
      return;
    }
    // In the message box and in a question Escape has its own meaning.
    const el = e.target as Element;
    if (!(open && (el === document.body || (box()?.contains(el) || (el.closest(".talk") && !el.closest("dialog")))))) return;
    e.preventDefault();
    e.stopImmediatePropagation();
    close(true);
    holding = true;
  }

  return {
    get open() { return open; },
    get query() { return query; },
    /** Typing goes to the nearest match. */
    set query(to: string) { query = to; asked = search(true); },
    get field() { return field; },
    set field(to) { field = to; },
    /** How many matches there are and which one the user is at, or nothing without words. */
    get count() { return !words ? "" : counting ? "Searching" : matches; },
    get counting() { return counting; },
    get told() { return told; },
    step, close, enter, keys, guard, again,
  };
}
