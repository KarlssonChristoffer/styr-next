<!-- The message box: text, pasted pictures, Claude Code's own commands after `/`, and the folder's files after `@`. -->
<script lang="ts">
  import { onMount, tick, untrack, type Snippet } from "svelte";
  import { innerHeight, innerWidth } from "svelte/reactivity/window";
  import { claimDraft, dismissCopy, dismissIncomplete, draftChanged, drafts, incomplete, keep, localCopies, interrupted, isUnsaved, unavailable,
    pictures, preserveConflict, protectCopies, receiveDraft, returnDraft } from "../lib/drafts.svelte";
  import { decide, found, type Found } from "../lib/earlier.svelte";
  import { styr, type Picture } from "../lib/styr.svelte";
  import { stagePicture } from "../lib/pictureStore";
  import { dictate } from "../lib/dictate.svelte";
  import { source } from "../lib/speechSource";
  import { base } from "../lib/words";
  import Icon from "./Icon.svelte";
  import Microphone from "./Microphone.svelte";
  import MicrophoneSign from "./MicrophoneSign.svelte";

  let { name, cwd, placeholder, onsend, ontype, choices, top, blocked = false, sendLabel = "Send" }: {
    /** Which draft this is: a thread's id, or "new". */
    name: string;
    /** The folder `@` finds files in. */
    cwd: string;
    placeholder: string;
    onsend: (text: string, images: Picture[], uuid?: string) => void | false | Promise<boolean>;
    ontype?: () => void;
    choices?: Snippet;
    top?: Snippet;
    blocked?: boolean;
    sendLabel?: string;
  } = $props();

  let text = $state(untrack(() => drafts[name] ?? ""));
  let images = $state<Picture[]>(untrack(() => pictures[name] ?? []));
  let conflict = $state(untrack(() => draftChanged(name)));
  let copyFailed = $state(untrack(() => conflict && !preserveConflict(name)));
  const copies = $derived([localCopies[name], interrupted[name]]);
  const missing = $derived(unavailable[name]);
  const recovery = $derived(incomplete[name]);
  let box: HTMLTextAreaElement;
  let picker: HTMLInputElement;
  let at = $state(0);
  let closed = $state("");
  let busy = $state(false);
  let savingFailed = $state(false);
  let reading = $state(0);
  let over = $state(false);

  interface Hint {
    name: string;
    about: string;
    /** The text with the hint in it, and where the cursor goes. */
    put: [string, number];
  }
  let caret = $state(0);
  let files = $state<string[]>([]);
  const slash = $derived(/^\/([\w:-]*)$/.exec(text)?.[1]);
  const mention = $derived(/(?:^|\s)@([^\s@]*)$/.exec(text.slice(0, caret))?.[1]);
  const commands = $derived.by((): Hint[] => {
    if (closed === text) return [];
    if (slash !== undefined) {
      const q = slash.toLowerCase();
      const found = (styr.engine?.commands ?? []).filter((c) => c.name.toLowerCase().includes(q));
      found.sort((a, b) => Number(b.name.startsWith(q)) - Number(a.name.startsWith(q)));
      return found.slice(0, 50).map((c) => ({ name: `/${c.name}`, about: c.description, put: [`/${c.name} `, c.name.length + 2] }));
    }
    if (mention === undefined) return [];
    const start = caret - mention.length;
    return files.map((f) => ({ name: base(f), about: f, put: [`${text.slice(0, start)}${f} ${text.slice(caret)}`, start + f.length + 1] }));
  });
  $effect(() => {
    const q = mention;
    if (q === undefined) {
      files = [];
      return;
    }
    let old = false;
    void styr.files(cwd, q).then((f) => old || ((files = f), (at = 0)));
    return () => (old = true);
  });
  const dictation = dictate(untrack(() => name), () => box);
  const cannotSend = $derived(dictation.busy || (!text.trim() && !images.length) || blocked || busy || reading > 0 || missing !== undefined || conflict || copies.some(Boolean) || recovery !== undefined);

  $effect(() => {
    void text;
    void innerWidth.current;
    const height = innerHeight.current ?? window.innerHeight;
    box.style.height = "0";
    // Whole lines only, so a long draft is never cut through its letters.
    const lines = Math.max(1, Math.floor(height * (height < 480 ? 0.2 : 0.4) / 24));
    box.style.height = `${Math.min(box.scrollHeight, lines * 24)}px`;
  });
  // Opening a pending first message in another window must not rewrite its creation record.
  // An edit this tab could not save is different: try again, and keep the warning if that fails.
  let opening = true;
  function save(value: string, attachments: Picture[]) {
    void keep(name, value, attachments).then(saved => {
      protectCopies();
      if (value !== text || attachments.length !== images.length) return;
      savingFailed = !saved && !!(value || attachments.length);
      if (!saved && draftChanged(name)) {
        conflict = true;
        copyFailed = !preserveConflict(name);
      }
    });
  }
  let deciding = $state(false);
  async function choose(item: Found, use: boolean) {
    deciding = true;
    if (!await decide(name, item, use)) styr.say("Could not save this text here, so it stays where it was. Check other windows and available space.");
    deciding = false;
    if (use) box?.focus();
  }
  /** Another window may have made room, or an older one removed a pin. */
  function retry(removed = false) {
    protectCopies(removed);
    if (conflict && copyFailed) copyFailed = !preserveConflict(name);
    else if (savingFailed && !conflict) save(text, $state.snapshot(images));
  }
  $effect(() => {
    const value = text;
    const attachments = $state.snapshot(images);
    if (opening) {
      opening = false;
      if (name === "new" && !untrack(() => isUnsaved(name))) return;
    }
    // A transfer can clear the source while this composer is still mounted.
    // Only track the input, never write it back in response to that clear.
    untrack(() => save(value, attachments));
  });

  export function focus() {
    box?.focus();
  }
  export function type(more: string) {
    box.focus();
    box.setRangeText(more, box.selectionStart, box.selectionEnd, "end");
    text = box.value;
    caret = box.selectionStart;
  }
  onMount(() => receiveDraft(name, (returned, more) => {
    text = returned;
    images = more;
  }));
  /** Typing never goes nowhere: with no field in focus, it goes here. */
  const elsewhere = (e: Event) => !(e.target as HTMLElement).closest?.("input, textarea, dialog");
  function stray(e: KeyboardEvent) {
    if (e.ctrlKey || e.metaKey || e.altKey || e.key.length !== 1 || !elsewhere(e)) return;
    if (e.key === " " && (e.target as HTMLElement).closest("button")) return;
    box.focus();
  }
  function strayPaste(e: ClipboardEvent) {
    if (e.defaultPrevented || !elsewhere(e)) return;
    const said = e.clipboardData?.getData("text/plain");
    if (e.clipboardData?.files.length) paste(e);
    else if (said) type(said);
  }

  async function send() {
    conflict = draftChanged(name);
    if (cannotSend) return;
    const [original, i] = [text, $state.snapshot(images)];
    const t = original.trim();
    busy = true;
    const notice = styr.toast;
    const outgoing: { delivery?: void | Promise<boolean> } = {};
    function dispatch(uuid?: string) {
      const result = onsend(t, i, uuid);
      if (result === false) return false;
      outgoing.delivery = result;
      text = "";
      images = [];
      return true;
    }
    // First messages already reserve their draft in beginCreation.
    if (name === "new") dispatch();
    else if (!await claimDraft(name, { text: original, images: i }, () => box?.isConnected && !blocked, dispatch)) {
      busy = false;
      conflict = draftChanged(name);
      if (!conflict && styr.toast === notice) styr.say("Draft not sent. Check the message, other windows and available storage.");
      return;
    }
    const ok = await outgoing.delivery;
    busy = false;
    // Not taken: the words come back instead of being lost.
    if (ok === false) await returnDraft(name, t, i);
  }

  function key(e: KeyboardEvent) {
    if (e.isComposing) return;
    if (commands.length) {
      const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
      if (step) at = (at + step + commands.length) % commands.length;
      else if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey)) use(commands[at]);
      else if (e.key === "Escape") {
        closed = text;
        e.stopPropagation();
      } else return;
      e.preventDefault();
      return;
    }
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      // A held key began somewhere else, such as on an answer above.
      if (!e.repeat) void send();
    }
  }
  const into = (el: HTMLElement) => el.scrollIntoView({ block: "nearest" });
  async function use(hint: Hint) {
    text = hint.put[0];
    await tick();
    box.focus();
    box.setSelectionRange(hint.put[1], hint.put[1]);
    caret = hint.put[1];
  }

  async function add(files: Iterable<File>) {
    reading++;
    try {
      for (const file of [...files]) await attach(file);
    } catch {
      styr.say("Could not read the image. Attach it again.");
    } finally {
      reading--;
    }
  }

  async function attach(file: File) {
    if (!/^image\/(png|jpeg|gif|webp)$/.test(file.type)) {
      styr.say(`${file.name} is not a supported image. Enter the file path so the agent can read it.`);
    } else if (file.size > 5 * 1024 * 1024) styr.say(`${file.name} is larger than 5 MB`);
    else {
      const url = await new Promise<string>((done, fail) => {
        const r = new FileReader();
        r.onerror = r.onabort = fail;
        r.onload = () => done(String(r.result));
        r.readAsDataURL(file);
      });
      const data = url.slice(url.indexOf(",") + 1);
      await stagePicture(data);
      if (!box?.isConnected) throw new Error();
      images.push({ media: file.type, data });
    }
  }
  function drop(e: DragEvent) {
    e.preventDefault();
    over = false;
    void add(e.dataTransfer?.files ?? []);
  }
  function paste(e: ClipboardEvent) {
    const files = [...(e.clipboardData?.files ?? [])];
    if (!files.length) return;
    e.preventDefault();
    void add(files);
  }
</script>

<!-- A file dropped beside the box would otherwise open in place of the whole window. -->
<svelte:window onstorage={(e) => {
  if (e.key === null || e.key.endsWith(":" + name)) {
    conflict = draftChanged(name);
    if (conflict) copyFailed = !preserveConflict(name);
  }
  if (e.newValue === null) retry(true);
}} onfocus={() => retry()} onkeydown={stray} onpaste={strayPaste} ondragover={(e) => (e.preventDefault(), (over = true))} ondragleave={(e) => e.relatedTarget || (over = false)} ondrop={drop} />

<div class={["composer", { over }]}>
  {#if commands.length}
    <div class="commands" role="listbox" aria-label={slash === undefined ? "Files" : "Commands"}>
      {#each commands as c, i (i)}
        <button role="option" aria-selected={i === at} class={{ at: i === at }} {@attach i === at && into} onpointermove={() => (at = i)} onclick={() => use(c)}><b>{c.name}</b><span>{c.about}</span></button>
      {/each}
    </div>
  {/if}
  {@render top?.()}
  {#if savingFailed && !conflict}
    <div class="recovery" role="alert">
      <strong>Draft not saved</strong>
      <p>Keep this window open. Copy your text and images before reloading or switching threads.</p>
    </div>
  {/if}
  {#if missing !== undefined}
    <div class="recovery" role="alert">
      <strong>A saved image is unavailable.</strong>
      <p>Sending is paused. Copy your text before reloading to try again. The saved draft is unchanged.</p>
      {#if missing}<pre>{missing}</pre>{/if}
    </div>
  {:else if conflict}
    <div class="recovery" role="alert">
      <strong>This draft changed in another window.</strong>
      {#if copyFailed}
        <p>This tab could not save your latest edits. Keep it open and copy your text and images before reloading.</p>
      {:else}
        <p>Sending is paused. Reload to see the saved draft and any local edits separately.</p>
      {/if}
    </div>
  {/if}
  {#each copies as local, slot}
  {#if local}
    <div class="recovery" role="alert">
      <strong>Local edits from this tab</strong>
      {#if local.missing}
        <p>An image is unavailable. Sending is paused. Copy your text and reload to try again before dismissing this copy.</p>
      {:else}
        <p>Sending is paused. Copy any text or save images you want to keep. Dismiss this copy to use the draft in the message box.</p>
      {/if}
      {#if local.unprotected}
        <p><strong>Images not protected.</strong> Storage is full. Keep this tab open and save the images, or free up space.</p>
      {/if}
      {#if local.text}<pre>{local.text}</pre>{/if}
      {#each local.images as p, i (i)}
        {#if /^image\/(png|jpeg|gif|webp)$/.test(p.media)}
          <a href="data:{p.media};base64,{p.data}" download={"attachment-" + (i + 1) + "." + p.media.slice(6)}>
            <img width="64" src="data:{p.media};base64,{p.data}" alt={"Save image " + (i + 1)} />
          </a>
        {/if}
      {/each}
      <button class="btn" onclick={() => dismissCopy(name, slot === 1)}>Dismiss local copy</button>
    </div>
  {/if}
  {/each}
  {#each found[name] ?? [] as item (item.key)}
    <div class="recovery" role="status">
      <strong>{item.sent ? "Message from earlier" : "Draft from earlier"}</strong>
      <p>{name === "new" ? "Styr cannot tell which thread or server this belongs to." : "This thread has a newer draft, or Styr could not move this one."}
        {#if item.sent}It may have been sent. Check your threads before sending it again.{/if}
        {#if item.missing}An image is no longer available.{/if}</p>
      {#if item.text}<pre>{item.text}</pre>{/if}
      {#each item.images as p, i (i)}
        {#if /^image\/(png|jpeg|gif|webp)$/.test(p.media)}<img width="64" src="data:{p.media};base64,{p.data}" alt={"Image " + (i + 1)} />{/if}
      {/each}
      <div class="choose">
        <button class="btn" disabled={deciding} onclick={() => choose(item, true)}>Add to message</button>
        <button class="btn quiet" disabled={deciding} onclick={() => choose(item, false)}>Delete</button>
      </div>
    </div>
  {/each}
  {#if recovery !== undefined}
    <div class="recovery" role="alert">
      <strong>Latest draft not saved</strong>
      {#if recovery}
        <p>Copy this text before dismissing. Reattach the images before sending.</p>
        <pre>{recovery}</pre>
      {:else}
        <p>Storage was full. Check the message and reattach any missing images.</p>
      {/if}
      <button class="btn" onclick={() => dismissIncomplete(name)}>Dismiss</button>
    </div>
  {/if}
  {#if images.length}
    <div class="images">
      {#each images as p, i (i)}
        <div><img src="data:{p.media};base64,{p.data}" alt="Attachment" /><button onclick={() => images.splice(i, 1)} aria-label="Remove image"><Icon name="x" size={12} /></button></div>
      {/each}
    </div>
  {/if}
  {#if source.works}<MicrophoneSign {dictation} />{/if}
  <textarea bind:this={box} bind:value={text} {placeholder} aria-label="Message" rows="1" onkeydown={key} onpaste={paste} oninput={() => ((at = 0), (caret = box.selectionStart), ontype?.())} onselect={(e) => (caret = e.currentTarget.selectionStart)} onclick={() => (caret = box.selectionStart)}></textarea>
  <div class="row">
    {@render choices?.()}
    <span class="gap"></span>
    <input bind:this={picker} type="file" accept="image/png,image/jpeg,image/gif,image/webp" multiple hidden onchange={() => (add(picker.files ?? []), (picker.value = ""))} />
    <button class="icon-btn" onclick={() => picker.click()} aria-label="Attach image" title="Attach or paste an image"><Icon name="image" /></button>
    {#if source.works}<Microphone {dictation} {focus} />{/if}
    <button class="send" onclick={send} disabled={cannotSend} aria-label={sendLabel} title="{sendLabel} (Enter)"><Icon name="up" /></button>
  </div>
</div>

<style>
  .recovery { margin: 12px 16px; max-height: 28vh; overflow: auto; font-size: 14px; line-height: 1.4; }
  .recovery p { margin: 4px 0 8px; color: var(--text-2); }
  .recovery pre { margin: 8px 0; padding: 8px; background: var(--raised); white-space: pre-wrap; overflow-wrap: anywhere; user-select: text; }
  .choose { display: flex; gap: 6px; }
  .composer { position: relative; border-radius: 16px; background: var(--surface); border: 1px solid var(--line-strong); transition: border-color 120ms; }
  .composer:focus-within { border-color: #828282; }
  .composer.over { border-color: var(--accent); background: var(--accent-bg); }
  textarea { display: block; width: calc(100% - 32px); min-height: 24px; margin: 14px 16px 10px; padding: 0; background: none; border: 0; resize: none; font-size: clamp(16px, 1.1vw, 19px); line-height: 24px; }
  textarea::placeholder { color: var(--muted); }
  .row { container-type: inline-size; display: flex; align-items: center; gap: 4px; padding: 2px 10px 10px; font-size: 13px; }
  .row button { flex: none; }
  .gap { flex: 1; }
  .send { display: grid; place-items: center; width: 32px; height: 32px; border-radius: 50%; background: var(--text); color: var(--side); transition: background 120ms; }
  .send:disabled { background: var(--raised); color: var(--muted); opacity: 1; }
  .row .icon-btn { order: -1; color: var(--text-2); }
  .row :global(.pick) { min-width: 0; }
  @container (max-width: 420px) {
    .row :global(.pick:first-child) { flex-shrink: 0; }
  }
  .row :global(.trigger span) { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .images { display: flex; gap: 8px; padding: 12px 16px 4px; overflow-x: auto; }
  .images div { position: relative; }
  .images img { height: min(64px, 12vh); max-width: 45vw; object-fit: contain; border-radius: var(--r-s); display: block; }
  .images button { position: absolute; top: -6px; right: -6px; display: grid; place-items: center; width: 20px; height: 20px; border-radius: 50%; background: var(--accent); color: var(--side); }
  .commands { position: absolute; left: 0; right: 0; bottom: calc(100% + 8px); z-index: 10; max-height: min(296px, 36vh); overflow-y: auto; padding: 4px; background: var(--raised); border: 1px solid var(--line-strong); border-radius: var(--r-l); box-shadow: 0 12px 32px rgb(0 0 0 / 40%); }
  .commands button { display: flex; gap: 12px; width: 100%; padding: 8px 12px; border-radius: var(--r-m); }
  .commands button.at { background: var(--hover); }
  .commands b { flex: none; max-width: 70%; overflow-wrap: anywhere; font: 500 13px/20px var(--mono); }
  .commands span { color: var(--muted); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  @media (max-height: 640px) {
    textarea { margin: 8px 12px; width: calc(100% - 24px); }
    .row { padding: 2px 8px 6px; }
  }
  @media (max-width: 480px) {
    .row { gap: 2px; padding-inline: 6px; }
  }
  @media (max-height: 360px) {
    textarea { margin-block: 2px; }
    .row { padding-block: 1px; }
  }
</style>
