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
  let editing = $state(false);
  let address = $state("");
  const focus = (el: HTMLInputElement) => el.focus();
  let cwd = $state<string>(localStorage.folder ?? "");
  let model = $state<string | null>(localStorage.model || null);
  let mode = $state<string | null>(localStorage.mode || null);
  const folder = $derived(cwd || styr.folders[0] || "");
  const options = $derived([...new Set([folder, ...styr.folders])].filter(Boolean).map((f) => ({ value: f, name: base(f), about: f })));

  $effect(() => composer.focus());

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
    if (editing || sshFolder(folder) || !folder || readied === wanted) return;
    readied = wanted;
    styr.prepare(folder, model, mode);
  }
  const send = (text: string, images: Picture[]) => styr.create(folder, text, images, model, mode);
</script>

<div class="new">
  <div class="inner">
    <div class="where">
      <h1>Ny tråd i</h1>
      <Pick label="Välj mapp" value={folder} {options} onpick={choose} search={options.length > 8} more={actions}>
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
    <Composer name="new" cwd={folder} placeholder="Vad ska agenten göra?" onsend={send} ontype={ready} blocked={!folder || editing} sendLabel="Starta tråden" bind:this={composer}>
      {#snippet choices()}
        <Choices {model} {mode} onmodel={(m) => ((model = m), (localStorage.model = m ?? ""))} onmode={(m) => ((mode = m), (localStorage.mode = m ?? ""))} />
      {/snippet}
    </Composer>
    {#if folder && !editing}<p title={folder}>{folder}</p>{/if}
    {#if !editing && !sshFolder(folder) && !styr.hasClaude}<p class="bad">Claude Code finns inte på datorn. Installera det och logga in, så fungerar Styr.</p>{/if}
  </div>
</div>

<style>
  .new { height: 100%; display: grid; align-content: center; padding: 24px 24px 12vh; }
  .inner { width: 100%; max-width: var(--column); margin: 0 auto; }
  .where { display: flex; align-items: center; gap: 4px; margin-bottom: 12px; }
  h1 { font-size: 20px; line-height: 32px; font-weight: 500; }
  .where :global(.trigger) { height: 40px; color: var(--accent); }
  .folder { display: inline-flex; align-items: center; gap: 8px; font-size: 20px; font-weight: 500; }
  .folder :global(svg:last-child) { rotate: 90deg; }
  p { margin-top: 12px; padding: 0 16px; font-size: 12px; color: var(--muted); overflow-wrap: anywhere; }
  form { margin-bottom: 16px; }
  label { font-weight: 500; }
  .address { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; margin: 6px 0; }
  input { flex: 1 1 220px; min-width: 0; height: 36px; border: 1px solid var(--line-strong); border-radius: var(--r-m); background: var(--raised); padding: 0 10px; }
  input:focus { border-color: var(--accent); }
  small { color: var(--muted); overflow-wrap: anywhere; }
  .bad { color: var(--red); font-size: 14px; }
</style>
