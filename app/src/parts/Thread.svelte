<!-- One thread: its name, what has been said, and the message box with whatever the agent waits for above it. -->
<script lang="ts">
  import { returnDraft } from "../lib/drafts.svelte";
  import { canPickFolder, openFolder, openUrl } from "../lib/native";
  import { styr, type Picture } from "../lib/styr.svelte";
  import type { AskItem, Thread, UserItem } from "../lib/types";
  import { inCopy, project, sshFolder, TESTS } from "../lib/words";
  import Ask from "./Ask.svelte";
  import Choices from "./Choices.svelte";
  import Composer from "./Composer.svelte";
  import Icon from "./Icon.svelte";
  import Now from "./Now.svelte";
  import Transcript from "./Transcript.svelte";

  let { thread }: { thread: Thread } = $props();
  let transcript: Transcript;
  let composer: Composer;
  let card = $state<Ask>();
  let naming = $state(false);

  const asks = $derived((styr.talks[thread.id]?.items ?? []).filter((i): i is AskItem => i.kind === "ask" && i.status === "open"));
  const ask = $derived(asks[0]);
  /** Asks once before putting away something that is not done. */
  let sure = $state(false);
  const loose = $derived(ask ? "Frågan får inget svar." : thread.unsent ? "Ett meddelande är inte skickat." : "");
  const working = $derived(thread.state === "working" || (thread.state === "needs_you" && !ask));
  const placeholder = $derived(
    ask ? (ask.what === "question" ? "Eller svara med egna ord" : ask.what === "plan" ? "Eller skriv vad som ska ändras i planen" : "Eller skriv vad agenten ska göra i stället") : working ? "Styr agenten medan den arbetar" : "Skriv till agenten",
  );

  $effect(() => composer.focus());

  function send(text: string, images: Picture[]): void | Promise<boolean> {
    if (ask && card && !images.length) return card.words(text);
    styr.send(thread.id, text, images);
    transcript.toEnd();
  }
  function finish() {
    if (thread.archived || thread.state === "working") return;
    if (loose && !sure) sure = true;
    else void styr.finish(thread.id);
  }
  /** What the user takes back goes to the box, to be changed and sent again. */
  async function takeBack(m: UserItem) {
    const { id } = thread;
    const images = await Promise.all(m.images.map((i) => styr.pictureData(i))).catch(() => null);
    if (!images) return styr.say("Bilderna gick inte att hämta, så meddelandet ligger kvar");
    if (!(await styr.withdraw(id, m.uuid))) return;
    returnDraft(id, m.text, images);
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
    const page = { PageUp: -1, PageDown: 1 }[e.key];
    const edge = (e.target as HTMLTextAreaElement).value ? undefined : { Home: -1, End: 1 }[e.key];
    if (!page && !(edge && e.ctrlKey)) return;
    e.preventDefault();
    transcript.scroll(page ?? 0, edge ?? 0);
  }} onkeydown={(e) => e.ctrlKey && e.key === "e" ? (e.preventDefault(), finish()) : e.key === "Escape" && !e.defaultPrevented && thread.state !== "idle" && thread.state !== "failed" && styr.stop(thread.id)} />

<header>
  <div class="names">
    {#if naming}<input class="title" value={thread.title} aria-label="Trådens namn" {@attach ready} onblur={rename} onkeydown={nameKey} />
    {:else}<button class="title" onclick={() => (naming = true)} title="Byt namn"><h1>{thread.title}</h1></button>{/if}
    <p>
      {#if canPickFolder && !sshFolder(thread.cwd)}<button class="folder" onclick={() => openFolder(thread.cwd).catch((e) => styr.say(String(e)))} title="Öppna {thread.cwd}">{project(thread.cwd)}{inCopy(thread.cwd) ? ", egen kopia" : ""}</button>{:else}<span title={thread.cwd}>{project(thread.cwd)}{inCopy(thread.cwd) ? ", egen kopia" : ""}</span>{/if}
      {#if thread.branch}<span class="branch"><Icon name="branch" size={12} />{thread.branch}</span>{/if}
      {#if thread.pr}<button onclick={() => openUrl(thread.pr!.url)} title={thread.pr.title}>Pull request {thread.pr.number ?? thread.pr.url.split("/").pop()}{thread.pr.state === "MERGED" ? ", inlagd" : thread.pr.state === "CLOSED" ? ", stängd" : thread.pr.isDraft ? ", utkast" : ""}</button>
        {#if thread.pr.state === "OPEN" && thread.pr.checks}<span class={thread.pr.checks}>{TESTS[thread.pr.checks]}</span>{/if}{/if}
    </p>
  </div>
  {#if thread.archived}
    <button class="btn quiet" onclick={() => styr.change(thread.id, { archived: false })}>Arkiverad<span class="back">Ta tillbaka</span></button>
  {:else if thread.state !== "working"}
    <button class="btn quiet" onclick={finish} onblur={() => (sure = false)} title="Lägg undan tråden (Ctrl+E). Den finns kvar under Arkiverade.">{#if sure && loose}<span class="loose">{loose}</span>Arkivera ändå{:else}Arkivera{/if}</button>
  {/if}
</header>

<div class="talk"><Transcript {thread} ontakeback={takeBack} bind:this={transcript} /></div>
{#if ask}
  <div class="decision">
    {#key ask.id}
      <Ask {ask} thread={thread.id} cwd={thread.cwd} more={asks.length - 1}
        type={(t) => composer.type(t)} focusComposer={() => composer?.focus()} bind:this={card} />
    {/key}
  </div>
{/if}

<div class="foot">
  {#if working || ask}<Now {thread} />{/if}
  <Composer name={thread.id} cwd={thread.cwd} {placeholder} onsend={send} ontype={() => styr.warm(thread.id)} bind:this={composer}>
    {#snippet choices()}
      <Choices model={thread.model} mode={thread.mode} modelNow={thread.model_now} modeNow={thread.mode_now} onmodel={(model) => styr.change(thread.id, { model })} onmode={(mode) => styr.change(thread.id, { mode })} />
    {/snippet}
  </Composer>
</div>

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
  header p button:hover { text-decoration: underline; }
  header p > :first-child { color: var(--text-2); font-weight: 500; max-width: 100%; overflow: hidden; text-overflow: ellipsis; }
  .branch { display: inline-flex; align-items: center; gap: 4px; min-width: 0; overflow: hidden; }
  .passed { color: var(--green); }
  .failed { color: var(--red); }
  .loose { color: var(--amber); }
  .back { color: var(--accent); }
  .talk { position: relative; display: flex; flex-direction: column; min-height: 0; }
  .decision { flex: none; width: min(var(--column), 100% - 48px); margin: 0 auto; max-height: 44vh; overflow-y: auto; border-radius: var(--r-l); border: 1px solid var(--line); }
  @media (max-height: 640px) { .decision { width: min(var(--column), 100% - 32px); } }
  .decision + .foot :global(textarea) { max-height: 16vh; }
  .foot { flex: none; width: 100%; max-width: calc(var(--column) + 48px); margin: auto auto 0; padding: 0 24px 20px; }
  @media (max-height: 640px) {
    header { padding: 8px max(16px, (100% - var(--column)) / 2); }
    header p { margin-top: 0; }
    h1 { font-size: 16px; }
    .foot { max-width: calc(var(--column) + 32px); padding: 0 16px 8px; }
  }
</style>
