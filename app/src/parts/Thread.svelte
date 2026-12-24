<!-- One thread: its name, what has been said, and the message box with whatever the agent waits for above it. -->
<script lang="ts">
  import { untrack } from "svelte";
  import { canPickFolder, openFolder, openUrl } from "../lib/native";
  import { styr, type Picture } from "../lib/styr.svelte";
  import type { AskItem, Thread, UserItem } from "../lib/types";
  import { inCopy, project, SEPARATE_COPY, sshFolder, TESTS } from "../lib/words";
  import Ask from "./Ask.svelte";
  import Changes from "./Changes.svelte";
  import Choices from "./Choices.svelte";
  import Composer from "./Composer.svelte";
  import Find from "./Find.svelte";
  import Icon from "./Icon.svelte";
  import Limit from "./Limit.svelte";
  import Now from "./Now.svelte";
  import Terminal from "./Terminal.svelte";
  import Transcript from "./Transcript.svelte";
  import Undo from "./Undo.svelte";

  let { thread }: { thread: Thread } = $props();
  let transcript: Transcript;
  let composer: Composer;
  let card = $state<Ask>();
  let naming = $state(false);
  let leaving = $state(false);
  let leave = $state<HTMLButtonElement>();
  const atWork = $derived(thread.state === "working" || thread.state === "needs_you");

  const folderLabel = $derived(project(thread.cwd) + (inCopy(thread.cwd) ? `, ${SEPARATE_COPY}` : ""));
  const asks = $derived((styr.talks[thread.id]?.items ?? []).filter((i): i is AskItem => i.kind === "ask" && i.status === "open"));
  const readyToSend = $derived(styr.historyReady(thread.id));
  const issue = $derived(styr.historyIssue[thread.id]);
  const ask = $derived(readyToSend ? asks[0] : undefined);
  const needsUpdate = $derived(!!ask && !styr.decisionIds);
  const waits = $derived(!!thread.limit?.wait);
  /** Asks once before putting away something that is not done. */
  let sure = $state(false);
  const loose = $derived(ask ? "The question will go unanswered." : waits ? "Styr will not continue this thread or send waiting messages." : thread.unsent ? "Check messages that need review before archiving." : "");
  // The yes was about what was open then. Anything else has to be asked about again.
  const about = $derived(loose && [...asks.map((a) => a.id), thread.unsent ?? 0, waits].join());
  $effect.pre(() => {
    void about;
    sure = false;
  });
  const working = $derived(thread.state === "working" || (thread.state === "needs_you" && !ask));
  const placeholder = $derived(
    ask ? (ask.what === "question" ? "Or write your own answer" : ask.what === "plan" ? "Suggest a change" : "Give other instructions") : waits ? "Write what to send when the limit opens" : working ? "Guide the agent" : "Message the agent",
  );

  $effect(() => composer.focus());

  const noUndo = $derived(styr.undo.why(thread.id));
  /** Files were being put back when Styr ended. */
  const cut = $derived(styr.undo.cut(thread.id));
  /** The message a point was saved for. None for one that was saved because files were put back. */
  function wordsAt(point: string | null) {
    const uuid = styr.undo.threads[thread.id]?.points.find((p) => p.id === point)?.uuid;
    const message = uuid && styr.talks[thread.id]?.items.find((i): i is UserItem => i.kind === "user" && i.uuid === uuid);
    return message ? message.text : null;
  }
  // Again after each reconnect, when the thread is read again.
  const id = $derived(thread.id);
  $effect(() => {
    if (!readyToSend) return;
    void id;
    untrack(() => void styr.undo.load(id));
    return () => styr.undo.close();
  });

  function send(text: string, images: Picture[], uuid?: string): void | false | Promise<boolean> {
    if (ask && card && !images.length) return card.words(text);
    if (!styr.send(thread.id, text, images, uuid)) return false;
    transcript.toEnd();
  }
  function finish() {
    if (!readyToSend || thread.archived || thread.state === "working") return;
    if (loose && !sure) sure = true;
    else void styr.finish(thread.id);
  }
  /** What the user takes back goes to the box, to be changed and sent again. */
  async function takeBack(m: UserItem) {
    const { id } = thread;
    await styr.withdraw(id, m);
  }
  function rename(e: Event) {
    naming = false;
    composer.focus();
    const title = (e.target as HTMLInputElement).value.trim();
    if (title && title !== thread.title) void styr.change(thread.id, { title });
  }
  function nameKey(e: KeyboardEvent) {
    if (e.key === "Enter") {
      // The box gets the focus; the key itself must not follow.
      e.preventDefault();
      (e.target as HTMLInputElement).blur();
    }
    if (e.key === "Escape") {
      e.stopPropagation();
      (e.target as HTMLInputElement).value = thread.title;
      naming = false;
    }
  }
  const ready = (el: HTMLInputElement) => el.select();
</script>

<svelte:window onkeydowncapture={(e) => {
    // Under the list nobody sees what these would do.
    if (styr.listing || styr.undo.looking || (e.target as Element).closest?.("dialog")) return;
    const page = { PageUp: -1, PageDown: 1 }[e.key];
    const edge = (e.target as HTMLTextAreaElement).value ? undefined : { Home: -1, End: 1 }[e.key];
    if (!page && !(edge && e.ctrlKey)) return;
    e.preventDefault();
    transcript.scroll(page ?? 0, edge ?? 0);
  }} onkeydown={(e) => styr.listing ? undefined : e.ctrlKey && e.key === "e" ? (e.preventDefault(), e.repeat || finish()) : e.key === "Escape" && !e.defaultPrevented && (readyToSend || thread.state === "working") && thread.state !== "idle" && thread.state !== "failed" && styr.stop(thread.id)} />

<header>
  <div class="names">
    {#if naming}<input class="title" value={thread.title} maxlength="200" aria-label="Thread title" {@attach ready} onblur={rename} onkeydown={nameKey} />
    {:else}<button class="title" onclick={() => (naming = true)} title="Rename"><h1>{thread.title}</h1></button>{/if}
    <p>
      {#if canPickFolder && !sshFolder(thread.cwd)}<button class="folder" onclick={() => openFolder(thread.cwd).catch((e) => styr.say(String(e)))} title="Open {thread.cwd}">{folderLabel}</button>{:else}<span title={thread.cwd}>{folderLabel}</span>{/if}
      {#if thread.branch}<span class="branch"><Icon name="branch" size={12} />{thread.branch}</span>{/if}
      {#if thread.pr}<button onclick={() => openUrl(thread.pr!.url)} title={thread.pr.title}>Pull request {thread.pr.number ?? thread.pr.url.split("/").pop()}{thread.pr.state === "MERGED" ? ", merged" : thread.pr.state === "CLOSED" ? ", closed" : thread.pr.isDraft ? ", draft" : ""}</button>
        {#if thread.pr.state === "OPEN" && thread.pr.checks}<span class={thread.pr.checks}>{TESTS[thread.pr.checks]}</span>{/if}{/if}
      {#if noUndo}<button class="no-undo" onclick={() => styr.say(noUndo)} title={noUndo}>No undo</button>{/if}
      {#if styr.canMove && thread.session && !atWork}<button bind:this={leave} aria-expanded={leaving} onclick={() => (leaving = !leaving)}>Continue in a terminal</button>{/if}
      {#if thread.background && !atWork}<button onclick={() => styr.stop(thread.id)}>Stop background work</button>{/if}
    </p>
  </div>
  {#if thread.archived}
    <button class="btn quiet" onclick={() => styr.change(thread.id, { archived: false })}>Archived<span class="back">Restore</span></button>
  {:else if thread.state !== "working"}
    <button class="btn quiet" disabled={!readyToSend} onclick={finish} onkeydown={(e) => e.repeat && e.key === "Enter" && e.preventDefault()} onblur={() => (sure = false)} title="Archive thread (Ctrl+E). Find it under Archived.">{#if sure && loose}<span class="loose">{loose}</span>Archive anyway{:else}Archive{/if}</button>
  {/if}
</header>

{#if leaving && !atWork}<Terminal thread={thread.id} onclose={() => ((leaving = false), leave?.focus())} />{/if}
<Find {thread} transcript={() => transcript} focusComposer={() => composer.focus()} />
<div class="talk" inert={!readyToSend}><Transcript {thread} ontakeback={takeBack} bind:this={transcript} /></div>
{#if needsUpdate}
  <p class="decision update" role="status">Update the Styr server and reopen this window to answer safely.</p>
{:else if ask}
  <div class="decision">
    {#key ask.id}
      <Ask {ask} thread={thread.id} cwd={thread.cwd} more={asks.length - 1}
        type={(t) => composer.type(t)} focusComposer={() => composer?.focus()} bind:this={card} />
    {/key}
  </div>
{/if}

<div class="foot">
  {#if issue}
    <div class="history" role="status">
      <span>{issue === "retrying" ? "Refreshing thread history…" : "Could not load the latest messages. Refresh before replying."}</span>
      <button class="btn quiet" disabled={issue === "retrying" || styr.link !== "on"} onclick={() => styr.retryHistory(thread.id)}>Refresh history</button>
    </div>
  {/if}
  {#if cut && readyToSend}
    <div class="history" role="status">
      <span>Putting files back was cut off halfway. Nothing is lost.</span>
      <span class="ways">
        <button class="btn quiet" disabled={working || !!ask} onclick={() => styr.undo.look(thread.id, cut.to!, wordsAt(cut.to))}>Finish it</button>
        <button class="btn quiet" disabled={working || !!ask} onclick={() => styr.undo.look(thread.id, cut.id, null)}>Undo it</button>
      </span>
    </div>
  {/if}
  {#if thread.state === "working" || (readyToSend && (working || ask))}<Now {thread} />{/if}
  <Changes {thread} />
  {#if thread.limit && readyToSend && thread.state !== "working" && !thread.archived}<Limit {thread} limit={thread.limit} />{/if}
  <Composer blocked={!readyToSend || needsUpdate} name={thread.id} cwd={thread.cwd} {placeholder} onsend={send} ontype={() => styr.warm(thread.id)} bind:this={composer}>
    {#snippet choices()}
      <Choices model={thread.model} mode={thread.mode} modelNow={thread.model_now} modeNow={thread.mode_now} onmodel={(model) => styr.change(thread.id, { model })} onmode={(mode) => styr.change(thread.id, { mode })} />
    {/snippet}
  </Composer>
</div>
<Undo ondone={() => (transcript.toEnd(), composer.focus())} />

<style>
  header { display: flex; align-items: center; gap: 16px; padding: 12px max(24px, (100% - var(--column)) / 2); border-bottom: 1px solid var(--line); }
  .names { flex: 1; min-width: 0; }
  .title { display: block; max-width: 100%; height: 24px; margin-left: -6px; padding: 0 6px; border-radius: var(--r-s); }
  button.title:hover { background: var(--hover); }
  input.title { width: 100%; background: var(--raised); border: 0; font-weight: 600; font-size: 16px; outline: 2px solid var(--accent); }
  h1 { font-size: 17px; line-height: 24px; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  header .btn { font-size: 13px; margin-right: -12px; }
  header p { margin-top: 2px; display: flex; flex-wrap: wrap; gap: 4px 12px; font-size: 13px; line-height: 16px; color: var(--muted); white-space: nowrap; overflow: hidden; }
  header p button { color: var(--accent); }
  header p .no-undo { color: var(--muted); }
  header p button:hover { text-decoration: underline; }
  header p > :first-child { color: var(--text-2); font-weight: 500; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .branch { display: inline-flex; align-items: center; gap: 4px; min-width: 0; overflow: hidden; }
  .passed { color: var(--green); }
  .failed { color: var(--red); }
  .loose { color: var(--amber); }
  .back { color: var(--accent); }
  .talk { position: relative; display: flex; flex-direction: column; min-height: 0; }
  .decision { flex: none; width: min(var(--column), 100% - 48px); margin: 0 auto; max-height: 44vh; overflow-y: auto; border-radius: var(--r-l); border: 1px solid var(--line); }
  div.decision { display: flex; flex-direction: column; }
  @media (max-height: 640px) { .decision { width: min(var(--column), 100% - 32px); } }
  .update { padding: 12px 16px; color: var(--text-2); }
  .decision + .foot :global(textarea) { max-height: 16vh; }
  .history { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 8px 0; color: var(--text-2); font-size: 13px; }
  .ways { flex: none; display: flex; flex-wrap: wrap; justify-content: flex-end; }
  .history button { flex: none; color: var(--accent); }
  .foot { flex: none; width: 100%; max-width: calc(var(--column) + 48px); margin: auto auto 0; padding: 0 24px 20px; }
  @media (max-height: 640px) {
    header { padding: 8px max(16px, (100% - var(--column)) / 2); }
    header p { margin-top: 0; }
    h1 { font-size: 16px; }
    .foot { max-width: calc(var(--column) + 32px); padding: 0 16px 8px; }
  }
  /* Too low for the name, the find box, a question and the text at once. */
  @media (height < 480px) { header:has(+ :global(.find)) { display: none; } }
  /* Zoomed in, a panel within the chat would hide some of the answers. Let the chat scroll as one page instead. */
  @media (width < 552px) and (height < 400px) {
    header { padding-block: 4px; }
    .names { display: flex; align-items: center; gap: 12px; }
    .names p { flex: none; max-width: 50%; }
    /* Below the find box, which stays at the top. */
    .talk { min-height: 72px; scroll-margin-top: 40px; }
    .decision { max-height: none; }
  }
</style>
