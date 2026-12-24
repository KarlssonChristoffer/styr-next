<!-- A small menu that opens from a button: the choice of folder, model and way of working. -->
<script lang="ts" generics="T extends string | null">
  import type { Snippet } from "svelte";
  import Icon from "./Icon.svelte";

  interface Option {
    value: T;
    name: string;
    about?: string;
  }
  let { value, options, label, current, onpick, button, up = false, search = false, more = [] }: {
    value: T;
    options: Option[];
    label: string;
    current?: string;
    onpick: (value: T) => void;
    button: Snippet;
    up?: boolean;
    search?: boolean;
    more?: { name: string; run: () => void }[];
  } = $props();

  const descriptionId = $props.id();
  let open = $state(false);
  let at = $state(0);
  let query = $state("");
  let root: HTMLElement;
  let trigger: HTMLButtonElement;
  const shown = $derived(options.filter((o) => `${o.name} ${o.about ?? ""}`.toLowerCase().includes(query.toLowerCase())));

  export function show() {
    trigger.focus();
    open = !open;
    query = "";
    at = Math.max(0, options.findIndex((o) => o.value === value));
  }
  function pick(o: Option | undefined) {
    if (!o) return;
    open = false;
    onpick(o.value);
    trigger.focus();
  }
  function key(e: KeyboardEvent) {
    if (!open || (e.key === "Enter" && e.target instanceof HTMLButtonElement && e.target.classList.contains("more"))) return;
    if (e.key === "Escape") {
      e.stopPropagation();
      open = false;
      trigger.focus();
    } else if (e.key === "ArrowDown") at = Math.min(at + 1, shown.length - 1);
    else if (e.key === "ArrowUp") at = Math.max(at - 1, 0);
    else if (e.key === "Enter") pick(shown[at]);
    else return;
    e.preventDefault();
  }
  // Position relative to the trigger even as the transcript grows behind the menu.
  function fit(menu: HTMLElement) {
    const place = () => {
      const rect = trigger.getBoundingClientRect();
      const above = rect.top - 12;
      const below = innerHeight - rect.bottom - 12;
      const upwards = up ? above >= 280 || above >= below : below < 220 && above > below;
      menu.classList.toggle("up", upwards);
      menu.style.maxHeight = Math.max(80, upwards ? above : below) + "px";
      menu.style.left = Math.min(0, innerWidth - 8 - rect.left - menu.offsetWidth) + "px";
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(document.querySelector("main") ?? document.body);
    observer.observe(trigger);
    window.addEventListener("resize", place);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
    };
  }
  const focus = (el: HTMLElement) => el.focus();
  // Scroll only the options. Scrolling the document before fit() pans narrow windows.
  function into(el: HTMLElement) {
    const list = el.parentElement!;
    const item = el.getBoundingClientRect();
    const bounds = list.getBoundingClientRect();
    if (item.top < bounds.top) list.scrollTop += item.top - bounds.top;
    else if (item.bottom > bounds.bottom) list.scrollTop += item.bottom - bounds.bottom;
  }
</script>

<svelte:window onpointerdown={(e) => open && !root.contains(e.target as Node) && (open = false)} />

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="pick" bind:this={root} onkeydown={key}>
  <button class={["trigger", { "with-arrow": up }]} bind:this={trigger} onclick={show} aria-label={label} aria-describedby={current ? descriptionId : undefined} aria-haspopup="listbox" aria-expanded={open} title={current ? `${label} · ${current}` : label}>
    {@render button()}
  </button>
  {#if current}<span hidden id={descriptionId}>{current}</span>{/if}
  {#if open}
    <div class="menu" {@attach fit}>
      {#if search}
        <input bind:value={query} oninput={() => (at = 0)} placeholder="Search" aria-label="Search" {@attach focus} />
      {/if}
      <div class="options" role="listbox" aria-label={label}>
        {#each shown as o, i (o.value)}
          <button role="option" aria-selected={o.value === value} class={{ at: i === at }} onfocus={() => (at = i)} onpointermove={() => (at = i)} onclick={() => pick(o)} {@attach i === at && into}>
            <span class="name">{o.name}</span>
            {#if o.about}<span class="about" title={o.about}>{o.about}</span>{/if}
            {#if o.value === value}<span class="chosen"><Icon name="check" size={14} /></span>{/if}
          </button>
        {:else}
          <p>No matches</p>
        {/each}
      </div>
      {#each more as action}
        <button class="more" onclick={() => ((open = false), action.run())}>{action.name}</button>
      {/each}
    </div>
  {/if}
</div>

<style>
  .pick { position: relative; }
  .trigger { display: inline-flex; align-items: center; gap: 6px; height: 32px; padding: 0 8px; border-radius: var(--r-m); color: var(--muted); max-width: 100%; }
  .trigger[aria-haspopup] { color: var(--text-2); }
  .trigger.with-arrow::after { content: ""; flex: none; width: 6px; height: 6px; border-right: 1px solid; border-bottom: 1px solid; transform: translateY(-2px) rotate(45deg); margin: 0 2px; opacity: 0.75; }
  .trigger:hover, .trigger[aria-expanded="true"] { background: var(--hover); color: var(--text); }
  @container (max-width: 420px) {
    .trigger.with-arrow { gap: 4px; padding-inline: 5px; }
  }
  .menu {
    display: flex; flex-direction: column; overflow-y: auto; position: absolute; top: calc(100% + 4px); left: 0; z-index: 20; width: min(320px, 100vw - 16px); padding: 4px;
    background: var(--raised); border: 1px solid var(--line-strong); border-radius: var(--r-l); box-shadow: 0 12px 32px rgb(0 0 0 / 40%);
  }
  .menu:global(.up) { top: auto; bottom: calc(100% + 4px); }
  .options { max-height: 320px; overflow-y: auto; }
  .options:has(+ .more) { max-height: min(320px, 26vh); }
  input { width: 100%; height: 36px; padding: 0 12px; background: none; border: 0; border-bottom: 1px solid var(--line); margin-bottom: 4px; }
  .options button, .more { display: grid; grid-template-columns: 1fr 16px; width: 100%; padding: 8px 12px; border-radius: var(--r-m); }
  .options button.at, .more:hover { background: var(--hover); }
  .name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .about { overflow-wrap: anywhere; grid-row: 2; color: var(--muted); font-size: 12px; line-height: 16px; }
  .menu:has(input) .about { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .menu:not(:has(input)) .name { white-space: normal; overflow-wrap: anywhere; }
  .chosen { grid-column: 2; grid-row: 1; align-self: center; color: var(--accent); }
  .more { border-top: 1px solid var(--line); border-radius: 0 0 var(--r-m) var(--r-m); margin-top: 4px; color: var(--text-2); }
  p { padding: 8px 12px; color: var(--muted); }
</style>
