<!-- The agent waits for the user: a question, a plan, or leave to do something. Sits above the message box, so it is
     never scrolled away. Writing in the box below answers it in the user's own words. -->
<script lang="ts" module>
  /** Requests with an answer on its way to the server, also while the user looks at another thread. */
  const flying = $state<Record<string, boolean>>({});
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import { answersTo, claimAnswer, drafts, keepAnswer, returnAnswer } from "../lib/drafts.svelte";
  import { leavesOut } from "../lib/markdown";
  import { parts, questions as readQuestions, told } from "../lib/request";
  import { pieces, room, type Piece } from "../lib/shown";
  import { styr } from "../lib/styr.svelte";
  import type { AskItem } from "../lib/types";
  import { base, project, rule } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Reply from "./Reply.svelte";

  let { ask, thread, cwd, more, type, focusComposer }: {
    ask: AskItem;
    thread: string;
    cwd: string;
    more: number;
    /** Puts text in the message box, for digits that turned out to be the start of a sentence. */
    type: (text: string) => void;
    focusComposer: () => void;
  } = $props();

  const questions = $derived(ask.what === "question" ? readQuestions(ask.input) : []);
  let given = $state<Record<string, string>>(untrack(resume));
  /** The questions among them answered in the user's own words. The saved answers can by now be another window's. */
  let inWords = untrack(() => answersTo(thread, ask.request)?.own ?? []);
  /** A click meant for the card before this one must not answer it. */
  let born = performance.now();
  /** Options by their place, since two can have the same words. */
  let picked = $state<number[]>([]);
  const sending = $derived(!!flying[ask.request]);
  /** The option a digit or an arrow points at. Enter takes it. */
  let mark = $state(-1);
  let panel: HTMLElement;
  let visibleHeight = $state(0);
  let contentHeight = $state(0);
  let scrolled = $state(0);
  let typed = "";
  // A choice begun before the list covered the card is not one Enter may take afterwards.
  $effect(() => {
    if (styr.listing) [mark, typed] = [-1, ""];
  });
  /** In a low, narrow window the whole chat scrolls, and can take the buttons with it. */
  function scroller() {
    const main = panel.closest("main");
    return main && getComputedStyle(main).overflowY === "auto" ? main : null;
  }
  // Show the request together with every way to answer it, after the message box has taken the focus. If all of it does
  // not fit, a question starts with its words. A command keeps its buttons in sight, and scrolls on its own.
  $effect(() => {
    void at; // The next question takes this one's place.
    void tick().then(() => {
      const view = panel?.isConnected && scroller();
      if (view) panel.scrollIntoView({ block: q || panel.offsetHeight <= view.clientHeight ? "start" : "end" });
    });
  });
  const at = $derived(questions.findIndex((q) => !Object.hasOwn(given, q.key)));
  const q = $derived(questions[Math.max(0, at)]);
  /** The words and descriptions of the options, which share what may be marked in them. */
  const choices = $derived.by(() => {
    const left = room();
    return (q?.options ?? []).map((o) => ({ label: pieces(o.label, false, left), description: pieces(o.description, false, left) }));
  });
  const whole = $derived.by(() => {
    if (ask.what === "question") return [];
    const left = room();
    // A plan is marked by Reply, and its source on its own.
    return parts(ask, left).map((part) => ({
      part,
      name: part.kind === "field" ? pieces(part.name, true, left) : [],
      text: part.kind === "change" ? [] : pieces(part.text, part.kind === "file", part.kind === "plan" ? room() : left),
    }));
  });
  const shown = $derived(whole.map((w) => w.part));
  /** The drawn plan goes on to the side, out of sight, as deep quotes and wide tables do. Stays so, or the source would close under the reader. */
  let wide = $state(false);
  function fits(box: HTMLElement) {
    const look = () => (wide ||= [...box.querySelectorAll(".block")].some((b) => b.scrollWidth > b.clientWidth + 1));
    look();
    const watch = new ResizeObserver(look);
    watch.observe(box);
    return () => watch.disconnect();
  }
  const command = $derived(shown.some((p) => p.kind === "command"));
  const file = $derived(shown.find((p) => p.kind === "file")?.text);
  /** The buttons under a permission or a plan, in the order their digits have. */
  const acts = $derived(
    ask.what === "question"
      ? []
      : [
          { name: ask.what === "plan" ? "Run plan" : "Allow once", run: () => answer("allow") },
          ...(ask.what === "permission" && ask.rules.length ? [{ name: "Allow in this thread", run: () => answer("allow_thread") }] : []),
          { name: ask.what === "plan" ? "Reject plan" : command ? "Deny command" : "Deny", run: () => answer("deny") },
        ],
  );

  const covers = $derived(rule(ask.rules));
  /** The user is answering in their own words, so no button is the obvious one. */
  const typing = $derived(!!drafts[thread]?.trim());
  const title = $derived(
    ask.what === "plan" ? "Proposed plan" : command ? "Allow this command?" : file !== undefined ? `Allow edits to ${base(file)}?` : ask.tool === "WebFetch" ? "Allow the agent to read this page?" : `Allow the agent to use ${ask.tool}?`,
  );

  /** The answers from before the user left the thread or the window was reloaded. */
  function resume() {
    const kept = { ...answersTo(thread, ask.request)?.given };
    const last = questions.at(-1)?.key;
    if (last !== undefined && questions.every((x) => Object.hasOwn(kept, x.key))) {
      // They were sent, but nothing says that they arrived. Never send them again unasked.
      delete kept[last];
      if (!flying[ask.request] && !ask.answer) void returnAnswer(thread, ask.request, last);
    }
    return kept;
  }
  async function answer(choice: string, message?: string, answers?: Record<string, string>): Promise<boolean> {
    if (sending || performance.now() - born < 400) return false;
    // Once it is answered the card is on its way out, and `ask` with it.
    const { request } = ask;
    flying[request] = true;
    const ok = await styr.answer(thread, { request, choice, message, answers });
    delete flying[request];
    focusComposer();
    return ok;
  }
  /** Saved before the next question shows. False when the user's own words could not be, and then nothing has changed. */
  function reply(text: string, own = false): false | Promise<boolean> {
    if (sending || performance.now() - born < 400) return Promise.resolve(false);
    const to = q.key;
    const next = { ...$state.snapshot(given), [to]: text };
    const whole = questions.every((x) => Object.hasOwn(next, x.key));
    const { request } = ask;
    const said = { request, given: next, own: [...inWords.filter((x) => x !== to && Object.hasOwn(next, x)), ...(own ? [to] : [])] };
    if (own && !claimAnswer(thread, said)) return false;
    if (!own && !whole) void keepAnswer(thread, said);
    given = next;
    inWords = said.own;
    picked = [];
    mark = -1;
    typed = "";
    if (!whole) {
      // The next question takes this one's place, so the same goes for it.
      born = performance.now();
      // An option with the same words would keep focus from the last question without being chosen in this one.
      // Enter in the message box would send a draft, so with one there nothing gets the focus.
      const from = document.activeElement;
      if (from instanceof HTMLElement && panel.contains(from)) typing ? from.blur() : focusComposer();
      return Promise.resolve(true);
    }
    return send(thread, request, next, to, own, questions);
  }
  async function send(id: string, request: string, answers: Record<string, string>, to: string, own: boolean, asked: typeof questions): Promise<boolean> {
    if (await answer("allow", undefined, told(asked, answers))) return true;
    delete given[to];
    // Its words go back to the message box here, together with the record of the answers. The box must not add them again.
    return own && returnAnswer(id, request, to);
  }
  /** What the user wrote in the message box, taken as the answer. */
  export function words(text: string): false | Promise<boolean> {
    // A digit alone may be meant for a button. Give it back rather than guess.
    if (/^\d$/.test(text) && (!q || (text > "0" && Number(text) <= q.options.length))) {
      styr.say(q ? "Empty the message box to choose by number, or answer in words." : "Empty the message box to choose by number, or reply in words.");
      return Promise.resolve(false);
    }
    return ask.what === "question" ? reply(text, true) : answer("deny", text);
  }
  // On a very short screen even the choices may need to scroll.
  function reveal(button: HTMLElement) {
    button.scrollIntoView({ block: "nearest", inline: "nearest" });
  }
  function markedButton() {
    return panel.querySelectorAll<HTMLButtonElement>(q ? ".options button" : "footer button")[mark];
  }
  function key(e: KeyboardEvent) {
    if (styr.listing || !(e.target instanceof HTMLElement)) return;
    let el = e.target;
    const modified = e.ctrlKey || e.altKey || e.metaKey;
    // The digits on the buttons also count with focus elsewhere, such as after a click in the thread or in the details.
    // Otherwise the message box would take the digit as the user's own words. Enter elsewhere never decides anything.
    if (/^[1-9]$/.test(e.key) && !modified && !sending && (el.closest(".what") || !el.closest(".ask, input, textarea, select, dialog"))) {
      if (document.querySelector(".pick [aria-expanded='true']")) {
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      focusComposer();
      if (document.activeElement instanceof HTMLElement) el = document.activeElement;
    }
    if (!(el.closest(".ask") || el.matches(".composer textarea"))) return;
    const onButton = el instanceof HTMLButtonElement;
    // A held Enter would go on to questions the user has not seen, or send a draft as the answer to one.
    if (e.repeat && e.key === "Enter" && (onButton || !e.shiftKey)) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    // A held key can activate a newly revealed button. Firefox also clicks on Ctrl+Enter.
    const confirmChoice = !q && mark >= 0 && (e.key === "Enter" || (onButton && e.key === " "));
    if (confirmChoice && (e.repeat || (onButton && modified))) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    if (modified || sending || ((el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) && el.value)) return;
    if (el.closest(".what")) {
      // Keep navigation inside the details independent of decision shortcuts.
      if (el.classList.contains("what")) {
        const step = Math.max(20, el.clientHeight - 20);
        const delta = { ArrowDown: 20, ArrowUp: -20, PageDown: step, PageUp: -step, Home: -el.scrollHeight, End: el.scrollHeight }[e.key];
        if (delta !== undefined) {
          e.preventDefault();
          reveal(el);
          el.scrollTop += delta;
        }
      }
      return;
    }
    if (e.key === "Escape" && (mark >= 0 || picked.length)) {
      // The first Esc lets go of the choice. The next one stops the agent.
      e.preventDefault();
      e.stopPropagation();
      [mark, typed, picked] = [-1, "", []];
      if (onButton) focusComposer();
      return;
    }
    // Scrolling or resizing can hide the selection again before confirmation.
    if (confirmChoice) {
      const button = markedButton();
      const bounds = panel.closest(".decision")?.getBoundingClientRect();
      const rect = button?.getBoundingClientRect();
      const view = scroller()?.getBoundingClientRect();
      if (bounds && rect && (rect.top < Math.max(bounds.top, view?.top ?? 0) || rect.bottom > Math.min(bounds.bottom, view?.bottom ?? Infinity))) {
        e.preventDefault();
        e.stopPropagation();
        reveal(button);
        return;
      }
    }
    // The mouse gives an option focus without the highlight. Show which one a key acts on before it does.
    if (el.closest(".options") && (e.key === "Enter" || e.key === " ") && (mark < 0 || el !== markedButton())) {
      e.preventDefault();
      e.stopPropagation();
      if (mark < 0) mark = [...panel.querySelectorAll(".options button")].indexOf(el);
      focusMarked();
      return;
    }
    const n = q ? q.options.length : acts.length;
    if (Number(e.key) >= 1 && Number(e.key) <= n) {
      mark = Number(e.key) - 1;
      if (!onButton) typed += e.key;
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      mark = mark < 0 ? (e.key === "ArrowDown" ? 0 : n - 1) : (mark + (e.key === "ArrowDown" ? 1 : -1) + n) % n;
      typed = "";
    } else if (e.key === "Enter" && !onButton) {
      if (mark >= 0 && !q) acts[mark].run();
      else if (mark >= 0) choose(mark);
      else if (picked.length) replyPicked();
      else return;
      typed = "";
      if (q?.multiSelect) mark = -1;
    } else {
      // Space ticks the option in focus. It does not begin a message.
      if (onButton && (!q || e.key === " ")) return;
      // "2 of them should be blue": the digit was the start of an answer in the user's own words.
      if (typed && e.key.length === 1) type(typed);
      if (e.key.length === 1 || e.key === "Backspace") {
        mark = -1;
        typed = "";
      }
      return;
    }
    // Enter and Space activate the focused button, so move focus with the highlight.
    if (mark >= 0) {
      if (onButton) focusMarked();
      const button = markedButton();
      if (button) reveal(button);
    }
    e.preventDefault();
    e.stopPropagation();
  }
  /** Losing focus takes the highlight from a button, so give it back. */
  function focusMarked() {
    const chosen = mark;
    markedButton()?.focus();
    mark = chosen;
  }
  /** A click beside the highlighted option leaves the highlight, and Enter must go on acting on that one. */
  function click(i: number) {
    typed = ""; // The digit was a choice, not the start of a message.
    void choose(i);
    if (mark >= 0 && mark !== i) focusMarked();
  }
  function choose(i: number) {
    if (!q.multiSelect) return reply(q.options[i].answer);
    picked = picked.includes(i) ? picked.filter((p) => p !== i) : [...picked, i];
  }
  const replyPicked = () => reply(picked.map((i) => q.options[i].answer).join(", "));
</script>

<!-- Before the message box gets the key: Enter there would mean send. -->
<svelte:window onkeydowncapture={key} />

{#snippet draw(all: Piece[])}{#each all as p, i (i)}{#if p.code}<mark>{p.code}</mark>{:else}{p.text}{/if}{/each}{/snippet}
{#snippet exact(text: string, line = false)}{@render draw(pieces(text, line))}{/snippet}

<section bind:this={panel} class="ask" aria-label="Waiting for you">
  {#if ask.what === "question" && q}
    <header>
      <h2>{@render exact(q.question)}</h2>
      {#if questions.length > 1}<span>{Math.max(0, at) + 1} of {questions.length}</span>{/if}
    </header>
    <div class="options">
      {#each q.options as o, i (i)}
        <button onclick={() => click(i)} disabled={sending}
          onfocus={(e) => e.currentTarget.matches(":focus-visible") && (mark = i)} onblur={() => (mark = -1)} class={{ marked: mark === i }} aria-pressed={q.multiSelect ? picked.includes(i) : undefined}>
          <kbd>{#if picked.includes(i)}<Icon name="check" size={12} />{:else}{i + 1}{/if}</kbd>
          <span><b>{@render draw(choices[i].label)}</b>{#if o.description}<small>{@render draw(choices[i].description)}</small>{/if}</span>
          {#if mark === i}<em>Enter to select</em>{/if}
        </button>
      {/each}
    </div>
    {#if q.multiSelect}<footer><button class="btn main" disabled={!picked.length || sending} onfocus={() => (mark = -1)} onclick={replyPicked}>Reply</button></footer>{/if}
  {:else}
    <header>
      <h2>{@render exact(title, true)}</h2>
      <span class="place" title={cwd}>{project(cwd)}</span>
      {#if more}<span>{more} more waiting</span>{/if}
    </header>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Only overflowing details need a tab stop for keyboard scrolling.) -->
    <div class="what" role="region" aria-label="Request details" bind:clientHeight={visibleHeight}
      onscroll={(e) => (scrolled = e.currentTarget.scrollTop)} tabindex={contentHeight > visibleHeight ? 0 : undefined}>
      <div class="details" bind:clientHeight={contentHeight}>
        {#each whole as { part: p, name, text }, i (i)}
          {#if p.kind === "plan"}<div {@attach fits}><Reply text={p.text} exact /></div>
            <!-- Open from the start when the drawn plan leaves out something that the agent reads, or has it out of sight. -->
            <details open={wide || leavesOut(p.text)}><summary>Plan as written</summary><div class="source">{@render draw(text)}</div></details>
          {:else if p.kind === "why"}<p class="why">{@render draw(text)}</p>
          {:else if p.kind === "command"}<pre>{@render draw(text)}</pre>
          {:else if p.kind === "file"}<p>{@render draw(text)}</p>
          {:else if p.kind === "change"}
            {#each p.notes as note (note)}<p class="all">{note}</p>{/each}
            <pre class="diff">{#each p.lines as l, i (i)}<span class={l.sign === "+" ? "plus" : l.sign === "-" ? "minus" : ""}>{l.sign} {@render draw(l.text)}{"\n"}</span>{/each}</pre>
          {:else}<div class="field"><b>{@render draw(name)}</b><pre>{@render draw(text)}</pre></div>{/if}
        {/each}
        {#if ask.reason && !/requires approval/i.test(ask.reason)}<p>{@render exact(ask.reason)}</p>{/if}
        {#if ask.what === "permission" && ask.rules.length}<p class="covers">What “Allow in this thread” would permit<br />{@render exact(covers || "Styr cannot tell. The rule that came with the request is empty.")}</p>{/if}
      </div>
    </div>
    <footer>
      <!-- Lies over the end of what shows, so it never moves a button. Gone once the end has been reached. -->
      {#if contentHeight - visibleHeight - scrolled > 4}<p class="more">More to read below</p>{/if}
      {#each acts as a, i (a.name)}
        <button class={["btn", { main: !typing && i === Math.max(0, mark), quiet: i === acts.length - 1 && (typing || mark !== i), deny: i === acts.length - 1, marked: mark === i }]} disabled={sending}
          onfocus={() => (mark = i)} onblur={() => (mark = -1)} onclick={a.run}>{a.name}{#if !typing}<kbd>{i + 1}</kbd>{/if}</button>
      {/each}
      {#if typing}<span class="hint">Press Enter to send your reply instead</span>{:else if mark >= 0}<span class="hint shortcut">Enter to select</span>{/if}
    </footer>
  {/if}
</section>

<style>
  .ask { background: var(--side); }
  /* Reserve the controls first. Only the request needs to scroll on a long command. */
  .ask:has(> .what) { display: flex; flex-direction: column; min-height: 0; }
  header, footer { flex: none; }
  header { display: flex; align-items: baseline; gap: 12px; padding: 14px 16px 10px; }
  h2 { flex: 1; overflow-wrap: anywhere; color: var(--text); font-size: 16px; line-height: 22px; font-weight: 600; }
  header span { color: var(--muted); font-size: 12px; }
  .place { max-width: 46%; overflow-wrap: anywhere; }
  /* Deny keeps its border's width when focus fills it. Losing 2 px could move it to another row before release. */
  footer .deny { border: 1px solid transparent; }
  footer .quiet { border-color: var(--line-strong); color: var(--text); }
  .options { display: grid; grid-template-columns: minmax(0, 1fr); gap: 4px; padding: 0 8px 12px; }
  .options button { display: flex; gap: 12px; padding: 8px; overflow-wrap: anywhere; border-radius: var(--r-m); }
  .options button:hover:not(:disabled), .options button[aria-pressed="true"] { background: var(--hover); }
  .options .marked { background: var(--hover); box-shadow: inset 0 0 0 1px var(--accent); }
  em { margin-left: auto; font-style: normal; font-size: 12px; color: var(--muted); }
  kbd { display: grid; place-items: center; width: 20px; height: 20px; border-radius: 4px; background: var(--raised); color: var(--text-2); font-size: 12px; flex: none; }
  b { display: block; font-weight: 500; }
  small { display: block; margin-top: 2px; font-size: 13px; line-height: 18px; color: var(--muted); }
  .what { min-height: 48px; max-height: 480px; overflow-y: auto; margin: 0 16px; }
  .details { display: flow-root; }
  .what .why { overflow-wrap: anywhere; margin: 0 0 8px; font-size: 14px; color: var(--text-2); }
  .what p { white-space: pre-wrap; }
  .what p:not(.why) { margin: 8px 0; font-size: 13px; color: var(--muted); overflow-wrap: anywhere; }
  /* No line of a plan goes on out of sight to the side. What still does makes its block wider, which `fits` looks for. */
  .what :global(.reply pre) { overflow-x: visible; }
  .what :global(.reply pre), .source { white-space: break-spaces; overflow-wrap: anywhere; }
  .what :global(ol[data-digits="2"]) { padding-left: 2.2em; }
  .what details { margin: 12px 0 8px; font-size: 13px; }
  .what summary { color: var(--text-2); cursor: pointer; }
  .source { margin-top: 4px; font-family: var(--mono); line-height: 20px; }
  pre { margin: 0; padding: 10px 12px; border-radius: var(--r-s); background: var(--bg); font-size: 14px; line-height: 20px; white-space: break-spaces; overflow-wrap: anywhere; overflow-x: hidden; }
  .plus, .minus { display: block; margin: 0 -12px; padding: 0 12px; }
  .plus { background: var(--green-bg); color: var(--green); }
  .minus { background: var(--red-bg); color: var(--red); }
  footer { position: relative; container-type: inline-size; display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 12px 16px 14px; }
  footer .btn { font-size: 14px; }
  footer kbd { width: 18px; height: 18px; background: color-mix(in srgb, currentColor 10%, transparent); color: inherit; font-size: 12px; }
  .btn.marked { box-shadow: 0 0 0 2px var(--surface), 0 0 0 3px var(--accent); }
  .field { margin-top: 8px; }
  .field:first-child { margin-top: 0; }
  .field b { margin: 0 0 4px; font-size: 13px; line-height: 18px; color: var(--text-2); overflow-wrap: anywhere; }
  .diff + .diff { margin-top: 4px; }
  .what p.all:not(.why) { color: var(--text); font-weight: 500; }
  /* The name of a character that would not show. Kept apart from the order of the text around it. */
  mark, .what :global(mark) { unicode-bidi: isolate; padding: 0 3px; border-radius: 3px; background: var(--amber); color: var(--bg); font: 600 11px/16px var(--mono); }
  .more { position: absolute; bottom: 100%; right: 28px; z-index: 1; padding: 2px 8px; border-radius: var(--r-s); background: var(--raised); color: var(--text); font-size: 12px; line-height: 16px; pointer-events: none; }
  .hint { margin-left: auto; font-size: 12px; color: var(--muted); }
  /* If the focus hint would wrap, pressing a button can move it before release. */
  @container (max-width: 620px) {
    .shortcut { display: none; }
  }
  @media (max-width: 380px) {
    footer .btn { padding-inline: 6px; gap: 4px; }
  }
  @media (max-height: 640px) {
    header, footer { padding: 8px 12px; }
    .what { margin: 0 12px; max-height: 22vh; }
    pre { padding-block: 4px; }
    h2 { font-size: 14px; }
  }
  @media (width < 552px) and (height < 400px) {
    header { padding-block: 4px; }
    footer { gap: 6px; padding-block: 6px; }
    footer .btn { height: 28px; }
    .what { max-height: 36vh; }
  }
</style>
