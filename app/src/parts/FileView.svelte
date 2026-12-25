<!-- A file an agent named, over the rest of the window. Shows what is in it and never runs any of it. -->
<script lang="ts">
  import { tick, untrack } from "svelte";
  import { files } from "../lib/files.svelte";
  import { size } from "../lib/named";
  import { canPickFolder, openFolder } from "../lib/native";
  import { styr } from "../lib/styr.svelte";
  import { ago, base } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Reply from "./Reply.svelte";

  /** More than this takes a while to draw as Markdown. */
  const DRAWN = 100_000;
  const DRAWN_LINES = 5000;
  /** The browser takes seconds to break a word this long, such as a picture written as letters. */
  const LONG_WORD = /\S{5000}/;
  const view = $derived(files.view);
  const file = $derived(view?.file);
  const name = $derived(base(file?.path ?? view?.name ?? ""));
  const text = $derived(file?.text ?? "");
  const lines = $derived(text ? text.split("\n").length - (text.endsWith("\n") ? 1 : 0) : 0);
  const numbers = $derived(Array.from({ length: lines }, (_, i) => i + 1).join("\n"));
  const canDraw = $derived(!!file?.markdown && text.length <= DRAWN && lines <= DRAWN_LINES && !LONG_WORD.test(text));
  /** What the user chose. Until then Markdown is drawn, unless a line was named. */
  let source = $state<boolean>();
  const drawn = $derived(canDraw && !(source ?? !!view?.line));
  const line = $derived(!drawn && view?.line && view.line <= lines ? view.line : 0);
  let broken = $state(false);
  let folderError = $state("");
  const later = $derived(!!view?.since && !!file && file.modified > view.since + 1000);
  /** Everything the user should know about what they see. */
  const notes = $derived.by(() => {
    if (!view || !file) return [];
    const all: string[] = [];
    if (view.now === "changed") all.push("This file has changed since you opened it.");
    if (view.now === "gone") all.push("This file is no longer there. This is what it held when you opened it.");
    if (view.now === "unknown") all.push("Styr could not check whether this file has changed.");
    if (file.shortened) all.push(`This file is long. Only the first ${lines.toLocaleString("en-GB")} lines are shown.`);
    if (file.damaged) all.push("Some letters could not be read.");
    if (file.kind === "text" && !drawn && view.line && !line) all.push(`Line ${view.line} is not in ${file.shortened ? "the part shown" : "this file"}.`);
    if (folderError) all.push(folderError);
    return all;
  });

  let box: HTMLDialogElement;
  let body = $state<HTMLElement>();
  let from: Element | null = null;
  $effect(() => {
    if (!view || box.open) return;
    source = undefined;
    folderError = "";
    from = document.activeElement;
    box.showModal();
  });
  $effect(() => {
    void file;
    broken = false;
  });
  // Straight to the line, once for each opened file. Reading a new version leaves the user where they are.
  let placed: unknown;
  $effect(() => {
    if (!view || !file || placed === view) return;
    placed = view;
    void tick().then(() => {
      if (!body) return;
      body.focus({ preventScroll: true });
      body.scrollTo(0, line ? (line - 1) * 20 - body.clientHeight / 3 : 0);
    });
  });
  $effect(() => {
    if (!view) return;
    const timer = setInterval(() => document.visibilityState === "visible" && files.look(), 2000);
    return () => clearInterval(timer);
  });
  // What was not there may be now.
  const settled = $derived(styr.link === "on" && styr.thread?.state !== "working");
  $effect(() => {
    if (settled) untrack(() => files.again());
  });

  /** Marking text in the file can end outside it. Only a whole press there closes. */
  let outside = false;
  let closed = -Infinity;
  let held = false;
  function close() {
    closed = performance.now();
    files.close();
    // The browser goes back by itself, unless the place it came from has been drawn anew.
    if (from?.isConnected) (from as HTMLElement).focus({ preventScroll: true });
    else document.querySelector<HTMLElement>("main textarea")?.focus({ preventScroll: true });
    from = null;
  }
  /** While a file is open no key may reach the thread behind it. Nor may the rest of the press that closed it: Esc stops the agent. */
  function key(e: KeyboardEvent) {
    // The browser tells that it has closed the box a moment after it did, and the next key can come first.
    if (view || box?.open) {
      held = true;
      e.stopImmediatePropagation();
      return;
    }
    if (!e.repeat) held = false;
    const again = e.key === "Escape" && e.timeStamp - closed < 400;
    if (again || (held && ["Escape", "Enter", " "].includes(e.key))) {
      e.preventDefault();
      e.stopImmediatePropagation();
    }
  }
  /** Nor may a picture dropped or pasted here, which would be attached unseen. */
  function dropped(e: DragEvent | ClipboardEvent) {
    if (!view && !box?.open) return;
    e.stopImmediatePropagation();
    if (!(e instanceof DragEvent)) return;
    // Otherwise the browser opens it in place of the window.
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
  }
</script>

<svelte:window onkeydowncapture={key} ondragovercapture={dropped} ondropcapture={dropped} onpastecapture={dropped} />

<!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
<dialog bind:this={box} aria-labelledby="file-name" onclose={close} onpointerdown={(e) => (outside = e.target === box)} onclick={(e) => outside && e.target === box && box.close()}>
  {#if view}
    <header>
      <div class="names">
        <h2 id="file-name">{name}</h2>
        {#if file && file.kind !== "gone"}
          <p title={file.path}>{#if file.path !== name}<span class="path">{file.path}</span>{/if}<span>{size(file.size)}</span><span>Changed {ago(file.modified)}{later ? ", after the agent named it" : ""}</span></p>
        {/if}
      </div>
      {#if canDraw}<button class="btn quiet" onclick={() => (source = drawn)}>{drawn ? "Show source" : "Show as page"}</button>{/if}
      {#if canPickFolder && file?.folder}<button class="btn quiet" onclick={() => openFolder(file.folder!).catch((e) => (folderError = String(e)))}>Show in folder</button>{/if}
      <button class="icon-btn" onclick={() => box.close()} aria-label="Close" title="Close (Esc)"><Icon name="x" /></button>
    </header>
    <div class={["notes", { some: notes.length }]} role="status">
      {#each notes as note (note)}<p>{note}</p>{/each}
      {#if view.now === "changed"}<button class="btn" onclick={() => { files.read(); body?.focus({ preventScroll: true }); }}>Show the new version</button>{/if}
    </div>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="body" bind:this={body} tabindex="0" role="region" aria-label="Contents">
      {#if view.error}<p class="say">{view.error}</p>
      {:else if !file}<p class="say wait">Opening</p>
      {:else if file.kind === "gone"}<p class="say">This file is no longer there. It may have been moved or removed since the agent named it.</p>
      {:else if file.kind === "secret"}
        <div class="say">
          <p>Files like this often hold passwords or keys. Styr has not read it.</p>
          <button class="btn" onclick={() => { files.read(true); body?.focus({ preventScroll: true }); }}>Show contents</button>
        </div>
      {:else if file.kind === "picture" && !broken}<div class="picture"><img src="data:{file.media};base64,{file.data}" alt={name} onerror={() => (broken = true)} /></div>
      {:else if file.kind === "picture"}<p class="say">This picture could not be shown. The file may be damaged.</p>
      {:else if file.too_large}<p class="say">This picture is too large to show here. The limit is {Math.round(file.limit! / 1024 / 1024)} MB.</p>
      {:else if file.kind === "other"}<p class="say">Styr cannot show what is in this kind of file.</p>
      {:else if !lines}<p class="say">This file is empty.</p>
      {:else if drawn}<div class="page"><Reply {text} colour={false} /></div>
      {:else}
        <div class="source">
          {#if line}<div class="here" style:top="{12 + (line - 1) * 20}px"></div>{/if}
          <pre class="numbers" aria-hidden="true">{numbers}</pre>
          <pre class="text">{text}</pre>
        </div>
      {/if}
    </div>
  {/if}
</dialog>

<style>
  dialog { width: min(1040px, 100vw - 48px); height: calc(100vh - 48px); max-width: none; max-height: none; margin: auto; padding: 0; border: 1px solid var(--line-strong); border-radius: var(--r-l); background: var(--bg); color: var(--text); overflow: hidden; }
  dialog[open] { display: flex; flex-direction: column; }
  dialog::backdrop { background: rgb(0 0 0 / 60%); }
  header { flex: none; display: flex; align-items: center; gap: 4px; padding: 10px 12px 10px 20px; border-bottom: 1px solid var(--line); }
  .names { flex: 1; min-width: 0; }
  h2 { font-size: 15px; line-height: 20px; font-weight: 600; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  header p { display: flex; flex-wrap: wrap; gap: 0 12px; font-size: 12px; line-height: 16px; color: var(--muted); }
  .path { min-width: 0; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  header .btn { padding: 0 8px; font-size: 13px; }
  .notes.some { flex: none; display: flex; flex-wrap: wrap; align-items: center; gap: 4px 16px; padding: 8px 20px; border-bottom: 1px solid var(--line); font-size: 13px; color: var(--amber); }
  .body { flex: 1; min-height: 0; overflow: auto; }
  .body:focus-visible { outline-offset: -2px; border-radius: 0 0 calc(var(--r-l) - 1px) calc(var(--r-l) - 1px); }
  .say { display: grid; justify-items: center; align-content: center; gap: 16px; min-height: 100%; padding: 24px; text-align: center; color: var(--text-2); }
  .wait { animation: late 0.3s 0.4s both; }
  @keyframes late { from { opacity: 0; } }
  .picture { display: grid; place-items: center; min-height: 100%; padding: 20px; }
  img { display: block; max-width: 100%; }
  .page { max-width: 780px; margin: 0 auto; padding: 20px 24px 32px; }
  /* Two texts side by side. A row for each line would make a long file slow. */
  .source { position: relative; display: flex; width: max-content; min-width: 100%; }
  pre { position: relative; margin: 0; padding: 12px 0; font-size: 13px; line-height: 20px; tab-size: 4; white-space: pre; }
  .numbers { position: sticky; left: 0; z-index: 1; flex: none; padding: 12px 12px 12px 20px; background: var(--bg); color: var(--muted); text-align: right; user-select: none; }
  .text { flex: 1; padding: 12px 20px 12px 4px; }
  .here { position: absolute; left: 0; right: 0; height: 20px; background: var(--accent-bg); }
  @media (width < 552px) {
    dialog { width: 100vw; height: 100vh; border: 0; border-radius: 0; }
    header { padding-left: 12px; }
    .notes.some { padding-inline: 12px; }
    .numbers { padding-left: 12px; }
    .page { padding-inline: 12px; }
  }
</style>
