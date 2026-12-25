<!-- The agent waits for the user: a question, a plan, or leave to do something. Sits above the message box, so it is
     never scrolled away. Writing in the box below answers it in the user's own words. -->
<script lang="ts" module>
  /** Requests with an answer on its way to the server, also while the user looks at another thread. */
  const flying = $state<Record<string, boolean>>({});
</script>

<script lang="ts">
  import { tick, untrack } from "svelte";
  import { progress } from "../lib/answers";
  import { changes } from "../lib/diff";
  import { answersTo, changesTo, drafts, returnAnswer } from "../lib/drafts.svelte";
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

  /** The saved answers, which are the same in every window and the ones that will be sent. */
  const now = $derived(progress(ask, answersTo(thread, ask.request)));
  const questions = $derived(now.questions);
  const at = $derived(now.at);
  const q = $derived(questions[at]);
  /** A click meant for the card before this one must not answer it. */
  let born = performance.now();
  let picked = $state<string[]>([]);
  /** The user's own words wait for their turn. Meanwhile a click must not answer the question before them. */
  let waiting = $state(false);
  const sending = $derived(!!flying[ask.request] || waiting || now.sent !== undefined);
  /** The option a digit or an arrow points at. Enter takes it. */
  let mark = $state(-1);
  let panel: HTMLElement;
  let visibleHeight = $state(0);
  let contentHeight = $state(0);
  let typed = "";
  /** The answers the user has had a chance to see. */
  let seen = untrack(() => changesTo(thread));
  $effect(() => {
    if (changesTo(thread) === seen) return;
    seen = changesTo(thread);
    untrack(() => {
      fresh();
      if (Object.keys(now.given).length) styr.say("Answers changed in another window. Check them before you continue.");
    });
  });
  // Also when another window sent them, or this one before a reload.
  $effect(() => {
    void answersTo(thread, ask.request)?.attempt;
    if (now.sent !== undefined) untrack(() => void styr.confirm(thread, ask.request, now.sent));
  });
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
  const command = $derived(/^(Bash|PowerShell)$/.test(ask.tool) ? String(ask.input.command ?? "") : "");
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
  const written = (v: unknown) => (typeof v === "string" ? v : JSON.stringify(v, null, 2));
  /** Whatever else a command was asked to run with. Never left out: it can be the part that matters. */
  const extra = $derived(command ? Object.entries(ask.input).filter(([k]) => !/^(command|description|timeout)$/.test(k)) : []);
  /** The user is answering in their own words, so no button is the obvious one. */
  const typing = $derived(!!drafts[thread]?.trim());
  const file = $derived((ask.input.file_path ?? ask.input.notebook_path) as string | undefined);
  const lines = $derived(changes(ask.tool, ask.input));
  const title = $derived(
    ask.what === "plan" ? "Proposed plan" : command ? "Allow this command?" : lines ? `Allow edits to ${base(file ?? "")}?` : ask.tool === "WebFetch" ? "Allow the agent to read this page?" : `Allow the agent to use ${ask.tool}?`,
  );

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
    const { request } = ask;
    const last = questions.every((x) => x === q || x.question in now.given);
    const taken = styr.reply(thread, ask, text, own, seen);
    if (!taken) return false;
    fresh();
    if (last) {
      flying[request] = true;
      void taken.finally(() => {
        delete flying[request];
        focusComposer();
      });
    }
    else {
      // An option with the same words would keep focus from the last question without being chosen in this one.
      // Enter in the message box would send a draft, so with one there nothing gets the focus.
      const from = document.activeElement;
      if (from instanceof HTMLElement && panel.contains(from)) typing ? from.blur() : focusComposer();
    }
    return taken;
  }
  /** Another question takes this one's place, so a click meant for this one must not answer it. */
  function fresh() {
    born = performance.now();
    [picked, mark, typed] = [[], -1, ""];
  }
  function change(question: string) {
    // The first press of a double click can move another answer's button to where the second one lands.
    if (sending || performance.now() - born < 400) return;
    fresh();
    void returnAnswer(thread, ask.request, question).then(focusComposer);
  }
  /**
   * Runs what takes and sends the user's own words, while no other window can answer. False when the question closed
   * before it was their turn: they were meant for it, and must not go to the agent as a message instead.
   */
  export async function turn(run: () => Promise<boolean>): Promise<boolean> {
    if (ask.what !== "question") return run();
    if (sending) return false;
    waiting = true;
    try {
      return await styr.turn(ask.request, async () => {
        waiting = false;
        return !!panel?.isConnected && run();
      });
    } finally {
      waiting = false;
    }
  }
  /** What the user wrote in the message box, taken as the answer. `turn` holds the turn meanwhile. */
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
      else if (mark >= 0) choose(q.options[mark].label);
      else if (picked.length) reply(picked.join(", "));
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
    void choose(q.options[i].label);
    if (mark >= 0 && mark !== i) focusMarked();
  }
  function choose(label: string) {
    if (!q.multiSelect) return reply(label);
    picked = picked.includes(label) ? picked.filter((p) => p !== label) : [...picked, label];
  }
</script>

<!-- Before the message box gets the key: Enter there would mean send. -->
<svelte:window onkeydowncapture={key} />

<section bind:this={panel} class="ask" aria-label="Waiting for you">
  {#if ask.what === "question" && q}
    <header>
      <h2>{q.question}</h2>
      {#if questions.length > 1}<span>{at + 1} of {questions.length}</span>{/if}
    </header>
    {#if Object.keys(now.given).length}
      <ul class="given" aria-label="Your answers">
        {#each questions.filter((x) => x.question in now.given) as x (x.question)}
          <li><span>{x.question} <b>{now.given[x.question]}</b></span><button onclick={() => change(x.question)} disabled={sending} aria-label={"Change the answer to: " + x.question}>Change</button></li>
        {/each}
      </ul>
    {/if}
    <div class="options">
      {#each q.options as o, i (o.label)}
        <button onclick={() => click(i)} disabled={sending}
          onfocus={(e) => e.currentTarget.matches(":focus-visible") && (mark = i)} onblur={() => (mark = -1)} class={{ marked: mark === i }} aria-pressed={q.multiSelect ? picked.includes(o.label) : undefined}>
          <kbd>{#if picked.includes(o.label)}<Icon name="check" size={12} />{:else}{i + 1}{/if}</kbd>
          <span><b>{o.label}</b>{#if o.description}<small>{o.description}</small>{/if}</span>
          {#if mark === i}<em>Enter to select</em>{/if}
        </button>
      {/each}
    </div>
    {#if q.multiSelect}<footer><button class="btn main" disabled={!picked.length || sending} onfocus={() => (mark = -1)} onclick={() => reply(picked.join(", "))}>Reply</button></footer>{/if}
  {:else}
    <header>
      <h2>{title}</h2>
      <span class="place" title={cwd}>{project(cwd)}</span>
      {#if more}<span>{more} more waiting</span>{/if}
    </header>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (Only overflowing details need a tab stop for keyboard scrolling.) -->
    <div class="what" role="region" aria-label="Request details" bind:clientHeight={visibleHeight}
      tabindex={contentHeight > visibleHeight ? 0 : undefined}>
      <div class="details" bind:clientHeight={contentHeight}>
        {#if ask.what === "plan"}
          <Reply text={ask.input.plan ?? ""} />
        {:else if command}
          {#if ask.input.description}<p class="why">{ask.input.description}</p>{/if}
          <pre>{command}</pre>
          {#if extra.length}<pre class="extra">{extra.map(([k, v]) => `${k}: ${written(v)}`).join("\n")}</pre>{/if}
        {:else if lines}
          <p>{file}</p>
          <pre class="diff">{#each lines as l, i (i)}<span class={l.sign === "+" ? "plus" : l.sign === "-" ? "minus" : ""}>{l.sign} {l.text}{"\n"}</span>{/each}</pre>
        {:else}
          <pre>{Object.entries(ask.input).map(([k, v]) => `${k}: ${written(v)}`).join("\n")}</pre>
        {/if}
        {#if ask.reason && !/requires approval/i.test(ask.reason)}<p>{ask.reason}</p>{/if}
        {#if ask.what === "permission" && covers}<p class="covers">What “Allow in this thread” would permit<br />{covers}</p>{/if}
      </div>
    </div>
    <footer>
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
  .given { max-height: 20vh; overflow-y: auto; margin: 0; padding: 0 16px 8px; list-style: none; font-size: 13px; line-height: 18px; color: var(--muted); }
  .given li { display: flex; align-items: baseline; gap: 12px; }
  .given span { flex: 1; min-width: 0; overflow-wrap: anywhere; }
  .given b { display: inline; color: var(--text-2); white-space: pre-wrap; }
  .given button { flex: none; color: var(--accent); }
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
  .what p:not(.why) { margin: 8px 0; font-size: 13px; color: var(--muted); overflow-wrap: anywhere; }
  pre { margin: 0; padding: 10px 12px; border-radius: var(--r-s); background: var(--bg); font-size: 14px; line-height: 20px; white-space: pre-wrap; overflow-wrap: anywhere; overflow-x: hidden; }
  .plus, .minus { display: block; margin: 0 -12px; padding: 0 12px; }
  .plus { background: var(--green-bg); color: var(--green); }
  .minus { background: var(--red-bg); color: var(--red); }
  footer { container-type: inline-size; display: flex; flex-wrap: wrap; align-items: center; gap: 8px; padding: 12px 16px 14px; }
  footer .btn { font-size: 14px; }
  footer kbd { width: 18px; height: 18px; background: color-mix(in srgb, currentColor 10%, transparent); color: inherit; font-size: 12px; }
  .btn.marked { box-shadow: 0 0 0 2px var(--surface), 0 0 0 3px var(--accent); }
  .extra { margin-top: 4px; color: var(--text-2); }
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
