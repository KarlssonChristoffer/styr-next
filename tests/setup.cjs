// What the browser tests share: which browsers to run, how they start and where the private server listens.
const fs = require("node:fs");
const path = require("node:path");

function playwright() {
  for (const name of ["playwright-core", "playwright"]) {
    try { return require(name); } catch (error) { if (error.code !== "MODULE_NOT_FOUND") throw error; }
  }
  throw Error("Put playwright-core or playwright on NODE_PATH");
}

/** The one named by ENGINE, or every browser the test supports when it is unset. Anything else stops the test at once. */
function engines(supported = ["firefox", "chrome", "webkit"]) {
  const { ENGINE } = process.env;
  if (ENGINE === undefined) return supported;
  if (supported.includes(ENGINE)) return [ENGINE];
  console.error(`ENGINE must be ${supported.join(", ")} here, or unset`);
  process.exit(2);
}

/** A browser that is missing or cannot start fails the test, and says so even where the test hides the details of errors. */
async function launch(name) {
  try {
    const { chromium, firefox, webkit } = playwright();
    const browser = await (name === "chrome" ? chromium.launch({ channel: "chrome" }) : { firefox, webkit }[name].launch());
    if (name === "webkit") watchNetwork(browser);
    return browser;
  } catch (error) {
    console.error(`Could not start ${name}: ${error.message}`);
    throw Error(`Could not start ${name}`);
  }
}

/**
 * WebKit's network process can crash. WebKit starts another without a word, but every localStorage and IndexedDB of a private
 * window is gone, and requests on their way fail. Say so, since a test then sees words disappear that Styr did store.
 * The test still fails or passes on what it checks.
 */
function watchNetwork(browser) {
  if (process.platform !== "linux") return;
  let pid, used = [];
  const timer = setInterval(() => {
    const open = browser.contexts();
    used = used.filter(context => open.includes(context));
    if (pid && !fs.existsSync("/proc/" + pid)) {
      // It also ends when no context needs it. One that had loaded a page and is still open does.
      if (used.length && browser.isConnected()) console.error("WebKit's network process crashed and took the stored data with it");
      pid = undefined;
    }
    const loaded = open.filter(context => !used.includes(context) && context.pages().some(page => /^http/.test(page.url())));
    used.push(...loaded);
    if (loaded.length || !pid) pid = networkProcess();
  }, 200).unref();
  browser.once("disconnected", () => clearInterval(timer));
}

/** The latest one that descends from this process. The one before it can still be on its way out. */
function networkProcess() {
  const all = new Map(), found = [];
  for (const pid of fs.readdirSync("/proc").filter(name => /^[0-9]+$/.test(name)).map(Number)) {
    try {
      const [, name, rest] = /^[0-9]+ [(](.*)[)] (.*)/s.exec(fs.readFileSync(`/proc/${pid}/stat`, "utf8"));
      const values = rest.split(" ");
      all.set(pid, { parent: Number(values[1]), started: Number(values[19]) });
      if (/^(WPE|WebKit)Network/.test(name)) found.push(pid);
    } catch { /* It has ended. */ }
  }
  const ours = pid => { while (pid && pid !== process.pid) pid = all.get(pid)?.parent; return !!pid; };
  return found.filter(ours).sort((a, b) => all.get(b).started - all.get(a).started)[0];
}

/** Empty until styrd can be reached. It creates the file first and then writes the port, so the file alone is not enough. */
function port(home) {
  try { return fs.readFileSync(path.join(home, "port"), "utf8").trim(); } catch { return ""; }
}

module.exports = { engines, launch, playwright, port };
