// Runs in the window beside its own code while a change is made. It opens the example the page around it asks for, and puts the
// reader back where they were when a saved change replaces something. It uses the window's own state, so it shows nothing of its own.
import { remember, restore } from "/src/lib/outbox.ts";
import { styr } from "/src/lib/styr.svelte.ts";

const KEPT = "gui-place";
const asked = new URLSearchParams(location.search);
const given = new URLSearchParams(location.hash.slice(1));
const id = asked.get("open");
const ask = matchMedia.bind(window);

if (asked.has("open")) {
  sessionStorage.removeItem(KEPT);
  localStorage.open = id;
}
const unsent = sessionStorage.getItem("gui-unsent");
sessionStorage.removeItem("gui-unsent");
if (unsent && id && given.has("token")) {
  // As when the window closed before the server had answered: its own code writes the message down, and finds it when it starts.
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(given.get("token")));
  restore(Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join(""));
  remember(id, { uuid: "00000000-0000-4000-8000-000000000001", text: unsent, images: [], error: null });
}

async function when(ready, ms = 10_000) {
  const end = Date.now() + ms;
  while (!ready() && Date.now() < end) await new Promise(done => setTimeout(done, 16));
  return ready();
}
const loaded = () => styr.link === "on" && (!styr.current || styr.talks[styr.current]?.rev >= 0);

async function open(thread, list = false) {
  await when(loaded);
  if (thread !== styr.current && (!thread || styr.threads[thread])) styr.open(thread);
  // A narrow window has room for one of them. Beside each other there is nothing to choose; App.svelte has the same width.
  styr.show(list && ask("(width < 552px)").matches);
  await when(loaded);
  parent.postMessage({ gui: "shown", thread }, location.origin);
}
if (asked.has("open")) void open(id || null, !!asked.get("list"));
addEventListener("message", e => {
  if (e.source === parent && e.origin === location.origin && e.data?.gui === "open") void open(e.data.thread, e.data.list);
});

// ---- Light and dark ----

/** The page around it chooses, since a browser only follows the computer. Every question about it gets the chosen answer. */
let look = localStorage.getItem("gui-look") ?? "dark";
const written = new WeakMap();
const answer = query => query.replace(/\(\s*prefers-color-scheme\s*:\s*(light|dark)\s*\)/g, (_, colours) => (colours === look ? "(min-width: 0)" : "(max-width: 0)"));
window.matchMedia = query => ask(answer(query));

function colour(rules) {
  for (const rule of rules) {
    if (rule instanceof CSSMediaRule) {
      if (!written.has(rule)) written.set(rule, rule.media.mediaText);
      const says = written.get(rule);
      const wanted = answer(says);
      if (wanted !== says && rule.media.mediaText !== wanted) rule.media.mediaText = wanted;
    }
    if (rule.cssRules) colour(rule.cssRules);
  }
}
function colourAll() {
  for (const sheet of document.styleSheets) colour(sheet.cssRules);
  const page = document.documentElement;
  page.style.colorScheme = "";
  // Decides `light-dark()`, scrollbars and fields, when the window says that it has both.
  if (/light/.test(getComputedStyle(page).colorScheme) && /dark/.test(getComputedStyle(page).colorScheme)) page.style.colorScheme = look;
}
// A saved change brings its styles again.
new MutationObserver(colourAll).observe(document.head, { childList: true, subtree: true, characterData: true });
addEventListener("load", colourAll);
addEventListener("message", e => {
  if (e.source !== parent || e.origin !== location.origin || !e.data?.look) return;
  look = e.data.look;
  colourAll();
});

// ---- Keeping the reader's place ----

/** Where an element is, as steps from the top. It holds as long as the change did not move things around. */
function way(el) {
  const steps = [];
  for (; el && el !== document.body; el = el.parentElement) steps.unshift([...el.parentElement.children].indexOf(el));
  return steps;
}
const find = steps => steps.reduce((el, n) => el?.children[n], document.body);

function noted() {
  // The conversation has its own way of remembering a place, down to the row. It is the one used between threads.
  styr.rememberPlace?.();
  const field = document.activeElement;
  const writes = field?.matches?.("textarea, input");
  return {
    thread: styr.current,
    place: styr.current ? styr.places.get(styr.current) : undefined,
    listing: styr.listing,
    // Lists and boxes beside the conversation.
    scrolled: [...document.querySelectorAll("body *")].filter(el => el.scrollTop > 0).map(el => [way(el), el.scrollTop]),
    field: writes ? [way(field), field.selectionStart, field.selectionEnd] : null,
  };
}

function putBack(kept) {
  if (kept.listing) styr.show(true);
  for (const [steps, top] of kept.scrolled) {
    const el = find(steps);
    // What scrolled by itself, or put its own place back, is left alone.
    if (el && !el.scrollTop) el.scrollTop = top;
  }
  if (!kept.field) return;
  const [steps, from, to] = kept.field;
  const field = find(steps);
  // A thread that opens focuses its message box by itself, with the cursor last. Another field was chosen since.
  if (!field?.matches("textarea, input") || (document.activeElement !== field && document.activeElement?.matches("textarea, input"))) return;
  field.focus({ preventScroll: true });
  field.setSelectionRange(from, to);
}

if (import.meta.hot) {
  let before;
  import.meta.hot.on("vite:beforeUpdate", () => (before = noted()));
  import.meta.hot.on("vite:afterUpdate", () => {
    const kept = before;
    before = undefined;
    // Svelte draws the new part in a moment.
    if (kept) requestAnimationFrame(() => putBack(kept));
  });
  // Some changes need the whole page again: what the window knows and does, rather than how a part of it looks.
  import.meta.hot.on("vite:beforeFullReload", () => sessionStorage.setItem(KEPT, JSON.stringify(noted())));
}
const kept = JSON.parse(sessionStorage.getItem(KEPT) ?? "null");
sessionStorage.removeItem(KEPT);
if (kept) {
  if (kept.thread && kept.place) styr.places.set(kept.thread, kept.place);
  void when(() => loaded() && document.querySelector("textarea")).then(async () => {
    // An archived thread is not opened by itself.
    if (kept.thread && kept.thread !== styr.current && styr.threads[kept.thread]) await open(kept.thread);
    requestAnimationFrame(() => putBack(kept));
  });
}
