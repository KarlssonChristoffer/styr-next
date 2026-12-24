<script lang="ts">
  import { flushSync } from "svelte";
  import { MediaQuery } from "svelte/reactivity";
  import { checkpointDrafts } from "./lib/drafts.svelte";
  import { styr } from "./lib/styr.svelte";
  import { asksUser, byNeed, shelf } from "./lib/words";
  import FileView from "./parts/FileView.svelte";
  import List from "./parts/List.svelte";
  import NewThread from "./parts/NewThread.svelte";
  import Thread from "./parts/Thread.svelte";

  let list = $state<List>();
  void styr.start();
  let lost = $state(false);
  // A blink of silence is nothing to tell about.
  $effect(() => {
    if (styr.link !== "lost") {
      lost = false;
      return;
    }
    const timer = setTimeout(() => (lost = true), 1500);
    return () => clearTimeout(timer);
  });
  const waiting = $derived(styr.list.filter((t) => shelf(t) === "you").length);
  $effect(() => {
    document.title = waiting ? `(${waiting}) Styr` : "Styr";
  });

  // Beside the 232px list the chat keeps at least 320px. Below that they take turns. Same width as in the styles.
  const narrow = new MediaQuery("width < 552px");
  let bar = $state<HTMLElement>();
  /** The preview hides the bar, since it has a switch of its own. */
  const alternates = () => narrow.current && !!bar && getComputedStyle(bar).display !== "none";
  const others = $derived(styr.list.filter((t) => asksUser(t) && (styr.listing || t.id !== styr.current)).length);
  let shownAt = -Infinity;
  let holding = false;
  function toList() {
    holding = true;
    flushSync(() => styr.show(true));
    document.querySelector<HTMLElement>("nav .here")?.focus();
  }
  function toChat() {
    if (!styr.listing) return;
    holding = true;
    flushSync(() => styr.show(false));
    // An open question keeps its place in a low window instead of giving way to the message box.
    document.querySelector<HTMLElement>("main textarea")?.focus({ preventScroll: true });
    shownAt = performance.now();
    chained = true;
  }
  // Whichever pane has the keyboard stays when the window narrows. A wide one shows both. Decided before either is
  // hidden, since that takes the focus away.
  $effect.pre(() => {
    if (!narrow.current) styr.show(false);
    else if (alternates() && document.activeElement?.closest("nav")) styr.show(true);
  });
  const stop = (e: Event) => (e.preventDefault(), e.stopImmediatePropagation());
  // What was meant for the list must not reach the chat behind it: a held key, a second Enter or Esc, or a double click.
  const early = (at: number) => !styr.listing && at - shownAt < 400;
  /** The gesture that brought back the chat may still go on. */
  let chained = false;
  /** The latest press, by mouse, touch or pen, and whether it belonged to the list. */
  let press = { at: -Infinity, x: 0, y: 0, stale: false };
  /** Under the pointer when the chat takes the place of the list. The bar with the switch stays where it is. */
  const inChat = (e: Event) => !styr.listing && !!(e.target as Element).closest("main, .toast");
  function pressed(e: PointerEvent) {
    // Windows lets users have up to 900 ms between the presses of a double click. Touch and pen may not count them at all.
    // Counted from when the chat appeared, so an ignored press does not make the wait longer.
    const again = chained && e.timeStamp - shownAt <= 1000 && Math.hypot(e.clientX - press.x, e.clientY - press.y) <= 40;
    press = { at: e.timeStamp, x: e.clientX, y: e.clientY, stale: again };
  }
  function mouseDown(e: MouseEvent) {
    // The system's own count, which knows the time the user has set. A third press is no longer part of a double click.
    if (chained && e.detail === 2) press.stale = true;
    if (!press.stale && !early(press.at)) chained = false;
    // Without this a button would take the focus, and the next Enter with it.
    else if (inChat(e)) stop(e);
  }
  function guardKey(e: KeyboardEvent) {
    if (!e.repeat) holding = false;
    const acts = e.key === "Enter" || e.key === "Escape";
    if ((holding && (acts || e.key === " ")) || (acts && early(e.timeStamp))) return stop(e);
    if (styr.listing && e.key === "Escape" && !(e.target instanceof HTMLInputElement)) {
      stop(e);
      toChat();
    }
  }
  function guardClick(e: MouseEvent) {
    // Judge a click by when its press began. One from the keyboard has none, and no count either.
    if (inChat(e) && (e.detail ? press.stale || early(press.at) : early(e.timeStamp))) stop(e);
  }

  /** Pasted and dropped text goes where typed letters go. A picture has no place there. Neither may reach the hidden chat. */
  function guardInsert(e: ClipboardEvent | DragEvent) {
    if (!styr.listing) return;
    const data = "clipboardData" in e ? e.clipboardData : e.dataTransfer;
    const text = data?.getData("text/plain");
    if (e.type === "paste" && text && e.target instanceof HTMLInputElement) return;
    stop(e);
    if (e.type === "dragover") return;
    if (text) list?.find(text);
    else if (data?.files.length) styr.say("Open the chat to attach an image.");
  }

  function key(e: KeyboardEvent) {
    // Letters go to the message box. While the list covers it, they go to the search.
    if (styr.listing && !e.ctrlKey && !e.metaKey && !e.altKey && e.key.length === 1 && e.key !== " " && !(e.target instanceof HTMLInputElement)) list?.find();
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    if (e.key === "n") styr.open(null);
    else if (e.key === "k") {
      if (alternates()) flushSync(() => styr.show(true));
      list?.find();
    } else if (e.key === "j") styr.nextWaiting();
    else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const order = (["you", "working", "rest"] as const).flatMap((s) => styr.list.filter((t) => shelf(t) === s).sort(s === "you" ? byNeed : () => 0));
      const at = order.findIndex((t) => t.id === styr.current);
      const next = order[at < 0 ? 0 : at + (e.key === "ArrowDown" ? 1 : -1)];
      if (next) styr.open(next.id);
    } else return;
    if (e.key !== "k") toChat();
    e.preventDefault();
  }
</script>

<svelte:window onkeydowncapture={guardKey} onkeyupcapture={() => (holding = false)} onpointerdowncapture={pressed} onmousedowncapture={mouseDown} onclickcapture={guardClick} onpastecapture={guardInsert} ondragovercapture={guardInsert} ondropcapture={guardInsert} onkeydown={key} onpagehide={checkpointDrafts} />

{#if styr.problem}
  <p class="problem">{styr.problem}</p>
{:else}
  <!-- Before the rest: its keys must be heard first while a file is open. -->
  <FileView />
  <div class={["app", { listing: styr.listing }]}>
    <div class="switch" bind:this={bar}>
      <button onclick={() => (styr.listing ? toChat() : toList())} aria-describedby="waiting">{styr.listing ? "Chat" : "Threads"}</button>
      <span id="waiting">{#if others}<i></i>{others} {styr.listing || !styr.current ? "" : others === 1 ? "other " : "others "}waiting{/if}</span>
    </div>
    <List bind:this={list} covered={narrow.current && !styr.listing} onchat={toChat} />
    <main>
      {#if styr.thread}
        {#key styr.thread.id}<Thread thread={styr.thread} />{/key}
      {:else if styr.link !== "connecting"}<NewThread />{:else}<p class="wait">Loading threads</p>{/if}
      {#if lost}<p class="lost" role="alert">Styr is reconnecting. Your draft is safe.{#if styr.away}<br />{styr.away}{/if}</p>{/if}
    </main>
  </div>
{/if}

<style>
  .app { display: flex; height: 100%; }
  main { position: relative; display: flex; flex-direction: column; flex: 1; min-width: 0; }
  .switch { display: none; }
  @media (width < 552px) {
    .app { display: grid; grid-template: auto minmax(0, 1fr) / minmax(0, 1fr); }
    .switch { display: flex; align-items: center; justify-content: space-between; padding: 0 16px 0 8px; background: var(--side); border-bottom: 1px solid var(--line); font-size: 13px; color: var(--text-2); }
    .switch button { height: 28px; padding: 0 8px; color: var(--accent); font-weight: 500; }
    .switch button:focus-visible { outline-offset: -2px; }
    .switch span { display: flex; align-items: center; gap: 6px; }
    .switch i { width: 7px; height: 7px; border-radius: 50%; background: var(--amber); }
    /* Both panes keep their size, so neither loses its place while the other one covers it. */
    .app > :global(nav), main { grid-area: 2 / 1; }
    main { min-height: 0; overflow-y: auto; }
    .listing main { visibility: hidden; }
    .listing .lost { visibility: visible; }
  }
  .problem { display: grid; place-items: center; height: 100%; padding: 32px; text-align: center; color: var(--text-2); }
  .wait { margin: auto; color: var(--muted); animation: late 0.3s 0.4s both; }
  @keyframes late { from { opacity: 0; } }
  .lost { overflow-wrap: anywhere; position: absolute; top: 72px; left: 50%; translate: -50%; z-index: 30; max-width: min(560px, 90%); padding: 10px 16px; border-radius: var(--r-m); background: var(--raised); border: 1px solid var(--line-strong); box-shadow: 0 8px 24px rgb(0 0 0 / 35%); }
  .lost { border-color: var(--amber); }
</style>
