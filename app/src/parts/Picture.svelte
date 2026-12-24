<!-- A picture in a thread. A click shows it as large as the window allows. -->
<script lang="ts">
  import { onDestroy } from "svelte";
  import { styr } from "../lib/styr.svelte";

  let { id, src }: { id?: number; src?: string } = $props();
  let large = $state<HTMLDialogElement>();
  let fetched = "";
  async function get() {
    if (src) return src;
    fetched = await styr.picture(id!);
    return fetched;
  }
  const from = get();
  onDestroy(() => fetched && URL.revokeObjectURL(fetched));
</script>

{#await from then url}
  <button onclick={() => large?.showModal()} aria-label="Visa bilden större"><img src={url} alt="" /></button>
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
  <dialog bind:this={large} onclick={() => large?.close()} onkeydown={(e) => e.stopPropagation()} aria-label="Bild"><img src={url} alt="" /></dialog>
{:catch}<span>Bilden gick inte att visa</span>{/await}

<style>
  button { display: block; border-radius: var(--r-m); overflow: hidden; cursor: zoom-in; }
  button img { display: block; max-width: 100%; max-height: 240px; min-height: 24px; background: var(--side); }
  button:hover img { filter: brightness(1.08); }
  dialog { margin: auto; padding: 0; border: 0; background: none; max-width: 94vw; max-height: 94vh; cursor: zoom-out; }
  dialog img { display: block; max-width: 94vw; max-height: 94vh; border-radius: var(--r-m); }
  dialog::backdrop { background: rgb(0 0 0 / 75%); }
  span { color: var(--muted); font-size: 13px; }
</style>
