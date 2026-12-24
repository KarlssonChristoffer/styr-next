// The menu around the window. The key comes after # in the address, which browsers do not send anywhere.
const $ = id => document.getElementById(id);
const given = new URLSearchParams(location.hash.slice(1));
if (given.has("key")) {
  sessionStorage.setItem("gui-key", given.get("key"));
  history.replaceState(null, "", location.pathname);
}
const frame = $("window");
const about = message => ($("about").textContent = message);

async function ask(action, body = {}) {
  const response = await fetch("/gui/" + action, {
    method: "POST", headers: { "content-type": "application/json", "x-gui-key": sessionStorage.getItem("gui-key") ?? "" }, body: JSON.stringify(body),
  }).catch(() => { throw Error("The command in the terminal has stopped. Start it again, then reload this page."); });
  const said = await response.json();
  if (!response.ok) throw Error(said.error);
  return said;
}

/** The server the window looks at now, and which jump is the latest. */
let shown = "";
let turn = 0;
let lookNote = "";

async function go(id, afresh = false) {
  const mine = ++turn;
  $("scene").value = id;
  sessionStorage.setItem("gui-scene", id);
  about(id === "many" ? "Making the threads…" : "");
  try {
    const at = await ask("go", { scene: id });
    if (mine !== turn) return;
    const ready = new Promise(done => {
      const hear = e => {
        if (e.source !== frame.contentWindow || e.origin !== location.origin || e.data?.gui !== "shown" || e.data.thread !== at.open) return;
        removeEventListener("message", hear);
        done();
      };
      addEventListener("message", hear);
    });
    const reload = afresh || shown !== at.server || at.unsent || at.offline;
    shown = at.offline ? "" : at.server;
    if (reload) {
      if (at.unsent) sessionStorage.setItem("gui-unsent", at.unsent);
      // A new number makes the browser load it again even when the rest is the same.
      frame.src = `/?${new URLSearchParams({ open: at.open ?? "", list: at.list ? 1 : "", n: Date.now() })}#${new URLSearchParams({ port: at.port, token: at.token })}`;
    } else frame.contentWindow.postMessage({ gui: "open", thread: at.open, list: at.list }, location.origin);
    await Promise.race([ready, new Promise(done => setTimeout(done, 15_000))]);
    if (mine !== turn) return;
    if (at.offline) await ask("unplug");
    about(lookNote);
    document.body.dataset.shown = id;
  } catch (error) {
    if (mine === turn) about(error.message);
  }
}

function press(group, chosen) {
  for (const button of document.querySelectorAll(`[data-${group}]`)) button.setAttribute("aria-pressed", button.dataset[group] === chosen);
}
function wide(width) {
  localStorage.setItem("gui-width", width);
  frame.style.width = width ? `min(100%, ${width}px)` : "100%";
  $("stage").classList.toggle("sized", !!width);
  press("width", width);
}
function look(colours) {
  localStorage.setItem("gui-look", colours);
  frame.contentWindow.postMessage({ look: colours }, location.origin);
  press("look", colours);
  lookNote = colours === "light" && !hasLight ? "Styr has no light colours yet, so this looks the same as dark." : "";
  about(lookNote);
}
let hasLight = true;

const step = by => {
  const all = [...$("scene").options];
  go(all[($("scene").selectedIndex + by + all.length) % all.length].value);
};
$("back").onclick = () => step(-1);
$("next").onclick = () => step(1);
$("again").onclick = () => go($("scene").value, true);
$("scene").onchange = () => go($("scene").value);
document.addEventListener("click", e => {
  const { width, look: colours } = e.target.dataset;
  if (width !== undefined) wide(width);
  // A change can have brought light colours since the page was opened.
  if (colours) void ask("list").then(({ light }) => (hasLight = light), () => {}).then(() => look(colours));
});

try {
  const start = await ask("list");
  hasLight = start.light;
  $("which").textContent = start.branch;
  document.title = `${start.branch} · Styr, being changed`;
  $("scene").append(...start.scenes.map(({ id, name }, i) => new Option(`${i + 1}. ${name}`, id)));
  wide(localStorage.getItem("gui-width") ?? "");
  look(localStorage.getItem("gui-look") ?? "dark");
  const last = new URLSearchParams(given).get("scene") ?? sessionStorage.getItem("gui-scene");
  await go(start.scenes.some(s => s.id === last) ? last : "tools");
} catch (error) {
  about(error.message);
}
