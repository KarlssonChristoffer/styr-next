<!-- Start: pick a folder, write, send. -->
<script lang="ts">
  import { canPickFolder, pickFolder } from "../lib/native";
  import { styr, type Picture } from "../lib/styr.svelte";
  import { base, sshFolder } from "../lib/words";
  import Choices from "./Choices.svelte";
  import Composer from "./Composer.svelte";
  import Icon from "./Icon.svelte";
  import Pick from "./Pick.svelte";

  let composer: Composer;
  let folders: Pick<string>;
  let editing = $state(false);
  let address = $state("");
  const focus = (el: HTMLInputElement) => el.focus();
  let cwd = $state<string>(localStorage.folder ?? "");
  let model = $state<string | null>(localStorage.model || null);
  let mode = $state<string | null>(localStorage.mode || null);
  const folder = $derived(cwd || styr.folders[0] || "");
  const PLACES = [
    { value: "here", name: "I mappen", about: "Agenten ändrar direkt i projektets filer" },
    { value: "copy", name: "Egen kopia", about: "Agenten arbetar på en egen gren från en sparad version. Lokala ändringar som inte checkats in följer inte med." },
  ];
  const options = $derived([...new Set([folder, ...styr.folders])].filter(Boolean).map((f) => ({ value: f, name: base(f), about: f })));

  $effect(() => composer.focus());
  let trusted = $state<boolean | null>(null);
  let git = $state(false);
  let copy = $state(localStorage.copy === "yes");
  $effect(() => {
    trusted = null;
    git = false;
    if (!folder || styr.link !== "on") return;
    let old = false;
    void styr.folder(folder).then((f) => old || ((trusted = f?.trusted ?? null), (git = !!f?.git)));
    return () => (old = true);
  });
  async function trust() {
    const chosen = folder;
    const approved = await styr.trust(chosen);
    if (folder === chosen) trusted = approved;
    composer.focus();
  }
  const recent = $derived(styr.folders.filter((f) => f !== folder).slice(0, 4));

  function choose(f: string) {
    editing = false;
    cwd = f;
    localStorage.folder = f;
    composer.focus();
  }
  async function other() {
    const f = await pickFolder();
    if (f) choose(f);
  }
  function remote() {
    address = sshFolder(folder) ? folder : "ssh://";
    editing = true;
  }
  function cancel() {
    editing = false;
    composer.focus();
  }
  const actions = [
    ...(canPickFolder ? [{ name: "Välj en annan mapp", run: other }] : []),
    { name: "Mapp via SSH", run: remote },
  ];
  let readied = "";
  function ready() {
    const wanted = JSON.stringify([folder, model, mode]);
    if (editing || sshFolder(folder) || !trusted || (git && copy) || readied === wanted) return;
    readied = wanted;
    styr.prepare(folder, model, mode);
  }
  const send = (text: string, images: Picture[]) => styr.create(folder, text, images, model, mode, git && copy);
</script>

<div class="new">
  <div class="inner">
    <div class="where">
      <h1>Ny tråd i</h1>
      <Pick bind:this={folders} label="Välj mapp" value={folder} {options} onpick={choose} search={options.length > 8} more={actions}>
        {#snippet button()}<span class="folder"><Icon name="folder" />{folder ? base(folder) : "välj mapp"}<Icon name="chevron" size={14} /></span>{/snippet}
      </Pick>
    </div>
    {#if editing}
      <form onsubmit={(e) => { e.preventDefault(); if (sshFolder(address)) choose(address); }}>
        <label for="remote-folder">Mapp via SSH</label>
        <div class="address">
          <input id="remote-folder" bind:value={address} spellcheck="false" autocomplete="off" {@attach focus}
            aria-describedby="ssh-hint" onkeydown={(e) => { if (e.key === "Escape") cancel(); }} />
          <button type="button" class="btn quiet" onclick={cancel}>Avbryt</button>
          <button class="btn main" disabled={!sshFolder(address)}>Välj</button>
        </div>
        <small id="ssh-hint">Ange datorns SSH-namn och hela sökvägen, till exempel ssh://bygg/home/dev/projekt</small>
      </form>
    {/if}
    <Composer name="new" cwd={folder} placeholder="Vad ska agenten göra?" onsend={send} ontype={ready} blocked={!folder || editing || trusted !== true} sendLabel="Starta tråden" bind:this={composer}>
      {#snippet top()}
        {#if !editing && trusted === false}
          <div class="trust">
            <h2>Litar du på {base(folder)}?</h2>
            <p>{folder}</p>
            <p>En mapp kan ha egna inställningar för Claude Code, och de kan starta program så fort en agent startar där. Säg ja till dina egna projekt. Har du hämtat mappen från någon annan, titta i den först.</p>
            <button class="btn main" onclick={trust}>Ja, jag litar på den</button>
            <button class="btn quiet" onclick={() => folders.show()}>Välj en annan mapp</button>
            <small>Du kan skicka när du har valt en mapp du litar på.</small>
          </div>
        {/if}
      {/snippet}
      {#snippet choices()}
        <Choices {model} {mode} onmodel={(m) => ((model = m), (localStorage.model = m ?? ""))} onmode={(m) => ((mode = m), (localStorage.mode = m ?? ""))} />
        {#if git}
          <Pick up label="Var agenten arbetar" value={copy ? "copy" : "here"} options={PLACES} onpick={(p) => ((copy = p === "copy"), (localStorage.copy = copy ? "yes" : ""))}>
            {#snippet button()}<span>{copy ? "Egen kopia" : "I mappen"}</span>{/snippet}
          </Pick>
        {/if}
      {/snippet}
    </Composer>
    {#if folder && !editing && trusted !== false}<p title={folder}>{folder}</p>{/if}
    {#if !editing && recent.length}
      <div class="recent">
        {#each recent as f (f)}<button onclick={() => choose(f)} title={f}><Icon name="folder" size={14} />{base(f)}</button>{/each}
      </div>
    {/if}
    {#if !editing && !sshFolder(folder) && !styr.hasClaude}<p class="bad">Claude Code finns inte på datorn. Installera det och logga in, så fungerar Styr.</p>{/if}
  </div>
</div>

<style>
  .new { height: 100%; overflow: auto; display: grid; align-content: safe center; grid-template-columns: minmax(0, 1fr); padding: 24px; }
  .inner { width: 100%; max-width: var(--column); margin: 0 auto; }
  .where { display: flex; align-items: center; gap: 4px; margin-bottom: 20px; }
  h1 { font-size: 23px; letter-spacing: -0.5px; line-height: 32px; font-weight: 500; }
  .where :global(.trigger) { height: 40px; color: var(--accent); }
  .folder { display: inline-flex; align-items: center; gap: 8px; font-size: 23px; letter-spacing: -0.5px; font-weight: 500; }
  .folder :global(svg:last-child) { rotate: 90deg; }
  p { margin-top: 12px; padding: 0 16px; font-size: 12px; color: var(--muted); overflow-wrap: anywhere; }
  form { margin-bottom: 16px; }
  label { font-weight: 500; }
  .address { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin: 6px 0; }
  input { flex: 1 1 220px; min-width: 0; height: 36px; border: 1px solid var(--line-strong); border-radius: var(--r-m); background: var(--raised); padding: 0 10px; }
  input:focus { border-color: var(--accent); }
  small { color: var(--muted); overflow-wrap: anywhere; }
  .trust { padding: 16px; border-bottom: 1px solid var(--line); }
  .trust small { display: block; margin-top: 8px; }
  .trust h2 { font-size: 15px; font-weight: 500; overflow-wrap: anywhere; }
  .trust p { margin: 4px 0 12px; padding: 0; font-size: 14px; line-height: 20px; color: var(--text-2); }
  .recent { display: flex; flex-wrap: wrap; gap: 4px; margin-top: 12px; padding: 0 4px; }
  .recent button { border: 1px solid var(--line-strong); display: flex; align-items: center; gap: 8px; height: 32px; padding: 0 12px; border-radius: var(--r-m); color: var(--text-2); }
  .recent button:hover { background: var(--hover); color: var(--text); }
  .bad { color: var(--red); font-size: 14px; }
</style>
