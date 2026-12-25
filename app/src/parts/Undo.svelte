<!-- Going back: exactly what will change, and one clear yes. Nothing is changed before that. -->
<script lang="ts">
  import { visible } from "../lib/diff";
  import { styr } from "../lib/styr.svelte";
  import { summary } from "../lib/undo.svelte";

  let { ondone }: { ondone: () => void } = $props();
  const undo = styr.undo;
  const now = $derived(undo.looking);
  const look = $derived(now?.look);
  const kinds = [
    ["change", "Change back"],
    ["restore", "Bring back"],
    ["remove", "Remove"],
  ] as const;
  const groups = $derived(kinds.map(([what, title]) => ({ title, paths: (look?.files ?? []).filter((f) => f.what === what).map((f) => f.path) })).filter((g) => g.paths.length));

  const open = (el: HTMLDialogElement) => el.showModal();
  async function yes() {
    if (await undo.yes()) ondone();
  }
</script>

{#if now}
  <!-- Keys in here are not for the thread behind it. -->
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <dialog {@attach open} aria-labelledby="undo-title" aria-describedby="undo-about" onkeydown={(e) => e.stopPropagation()} oncancel={(e) => now.busy && e.preventDefault()} onclose={() => undo.close()}>
    <h2 id="undo-title">{now.words === null ? "Undo this step" : "Undo from this message"}</h2>
    {#if now.words}<blockquote>{now.words}</blockquote>{/if}
    <p id="undo-about">{now.words === null ? "The files go back to how they were just before this step." : "The files go back to how they were before the agent read it."}</p>

    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <div class="what" role="group" aria-label="What will change" tabindex="0" aria-busy={!look && !now.error}>
      {#if now.error}
        <p class="error" role="alert">{now.error}</p>
      {:else if !look}
        <p class="quiet">Comparing the files</p>
      {:else}
        {#if !groups.length}<p>Nothing to put back. The files Styr saved are already as they were then.</p>{/if}
        {#each groups as group (group.title)}
          <h3>{group.title} <span>{group.paths.length}</span></h3>
          <ul>{#each group.paths as path, i (i)}<li>{visible(path)}</li>{/each}</ul>
        {/each}
        <p class="quiet">Files that Git ignored then were not saved. They stay as they are now, also if the agent changed or deleted them.</p>
        {#if look.kept.length}
          <h3>Leave as they are now <span>{look.kept.length}</span></h3>
          <ul>{#each look.kept as { path, why }, i (i)}<li>{visible(path)}<small>{why}</small></li>{/each}</ul>
        {/if}
      {/if}
    </div>

    {#if look && groups.length}
      <div class="facts">
        {#if look.commits}<p>{look.commits === 1 ? "1 commit has" : `${look.commits} commits have`} been made since then and will stay. Only the files go back.</p>
        {:else if look.moved}<p>The branch has moved since then and will stay where it is. Only the files go back.</p>{/if}
        <p>The files as they are now are saved first, so you can undo this too. The conversation stays, and the agent is not told.</p>
      </div>
    {/if}
    <div class="choices">
      <!-- svelte-ignore a11y_autofocus -->
      <button class="btn quiet" autofocus disabled={now.busy} onclick={() => undo.close()}>{look && groups.length ? "Cancel" : "Close"}</button>
      {#if now.error}<button class="btn" onclick={() => undo.again()}>Look again</button>
      {:else if look && groups.length}<button class="btn main" disabled={now.busy} onclick={yes}>{now.busy ? "Putting back" : `Put back ${summary(look.files.length)}`}</button>{/if}
    </div>
  </dialog>
{/if}

<style>
  dialog { width: min(560px, 100vw - 32px); max-height: min(680px, 100vh - 32px); margin: auto; padding: 20px; border: 1px solid var(--line-strong); border-radius: var(--r-l); background: var(--side); color: var(--text-2); }
  dialog[open] { display: flex; flex-direction: column; gap: 12px; }
  dialog::backdrop { background: rgb(0 0 0 / 60%); }
  h2 { font-size: 17px; line-height: 24px; font-weight: 600; color: var(--text); }
  blockquote { flex: none; margin: 0; padding: 8px 12px; border-radius: var(--r-m); background: var(--surface); color: var(--text); overflow-wrap: anywhere; display: -webkit-box; -webkit-line-clamp: 2; line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden; max-height: 64px; }
  .what { flex: 1; min-height: 72px; overflow-y: auto; padding: 12px; border: 1px solid var(--line); border-radius: var(--r-m); background: var(--bg); }
  h3 { font-size: 13px; font-weight: 600; color: var(--text); }
  h3 span { margin-left: 4px; font-weight: 400; color: var(--muted); }
  ul { padding: 4px 0 0; list-style: none; }
  ul + h3 { margin-top: 12px; }
  li { padding: 2px 0; font-family: var(--mono); font-size: 13px; overflow-wrap: anywhere; white-space: pre-wrap; }
  li small { display: block; font-family: var(--font); font-size: 12px; color: var(--muted); }
  .quiet { color: var(--muted); }
  .error { color: var(--red); overflow-wrap: anywhere; }
  .facts { display: grid; gap: 4px; font-size: 13px; color: var(--muted); }
  .facts p:not(:last-child) { color: var(--text-2); }
  .choices { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 8px; }
  /* Low, or zoomed in: all of it scrolls instead of a small part. */
  @media (max-height: 480px) {
    dialog { padding: 12px 16px; }
    dialog[open] { display: grid; }
    .what { max-height: none; overflow: visible; }
  }
</style>
