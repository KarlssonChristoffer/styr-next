<script lang="ts">
  import { styr } from "./lib/styr.svelte";
  import { byNeed, shelf } from "./lib/words";
  import List from "./parts/List.svelte";
  import NewThread from "./parts/NewThread.svelte";
  import Thread from "./parts/Thread.svelte";

  let list = $state<List>();
  void styr.start();
  let lost = $state(false);
  // A blink of silence is nothing to tell about.
  $effect(() => {
    if (styr.link !== "lost") {
      lost = false;
      return;
    }
    const timer = setTimeout(() => (lost = true), 1500);
    return () => clearTimeout(timer);
  });
  const waiting = $derived(styr.list.filter((t) => shelf(t) === "you").length);
  $effect(() => {
    document.title = waiting ? `(${waiting}) Styr` : "Styr";
  });

  function key(e: KeyboardEvent) {
    if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
    if (e.key === "n") styr.open(null);
    else if (e.key === "k") list?.find();
    else if (e.key === "j") styr.nextWaiting();
    else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      const order = (["you", "working", "rest"] as const).flatMap((s) => styr.list.filter((t) => shelf(t) === s).sort(s === "you" ? byNeed : () => 0));
      const at = order.findIndex((t) => t.id === styr.current);
      const next = order[at < 0 ? 0 : at + (e.key === "ArrowDown" ? 1 : -1)];
      if (next) styr.open(next.id);
    } else return;
    e.preventDefault();
  }
</script>

<svelte:window onkeydown={key} />

{#if styr.problem}
  <p class="problem">{styr.problem}</p>
{:else}
  <div class="app">
    <List bind:this={list} />
    <main>
      {#if styr.thread}
        {#key styr.thread.id}<Thread thread={styr.thread} />{/key}
      {:else if styr.link !== "connecting"}<NewThread />{/if}
      {#if lost}<p class="lost" role="alert">Styrs server svarar inte. Försöker igen. Det du skriver finns kvar.</p>{/if}
      {#if styr.toast}
        <div class="toast" role="status">{styr.toast.text}{#if styr.toast.undo}<button onclick={() => (styr.toast?.undo?.(), (styr.toast = null))}>Ångra</button>{/if}</div>
      {/if}
    </main>
  </div>
{/if}

<style>
  .app { display: flex; height: 100%; }
  main { position: relative; display: flex; flex-direction: column; flex: 1; min-width: 0; }
  .problem { display: grid; place-items: center; height: 100%; padding: 32px; text-align: center; color: var(--text-2); }
  .lost, .toast { position: absolute; top: 72px; left: 50%; translate: -50%; z-index: 30; max-width: min(560px, 90%); padding: 10px 16px; border-radius: var(--r-m); background: var(--raised); border: 1px solid var(--line-strong); box-shadow: 0 8px 24px rgb(0 0 0 / 35%); }
  .lost { border-color: var(--amber); }
  .toast { display: flex; gap: 16px; }
  .toast button { color: var(--accent); font-weight: 500; }
</style>
