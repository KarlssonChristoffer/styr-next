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
  let known;
  const timer = setInterval(() => {
    if (known) {
      if (fs.existsSync("/proc/" + known.pid)) return;
      // With the browser gone as well, it was closed.
      if (browser.isConnected() && fs.existsSync("/proc/" + known.parent)) console.error("WebKit's network process crashed and took the stored data with it");
    }
    known = networkProcess(process.pid);
  }, 200).unref();
  browser.once("disconnected", () => clearInterval(timer));
}

/** The first one that descends from this process. */
function networkProcess(root) {
  const parents = new Map(), found = [];
  for (const pid of fs.readdirSync("/proc").filter(name => /^[0-9]+$/.test(name)).map(Number)) {
    try {
      const [, name, parent] = /^[0-9]+ [(](.*)[)] . ([0-9]+)/s.exec(fs.readFileSync(`/proc/${pid}/stat`, "utf8"));
      parents.set(pid, Number(parent));
      if (/^(WPE|WebKit)Network/.test(name)) found.push(pid);
    } catch { /* It has ended. */ }
  }
  const pid = found.find(pid => { while (pid && pid !== root) pid = parents.get(pid); return pid; });
  return pid && { pid, parent: parents.get(pid) };
}

/** Empty until styrd can be reached. It creates the file first and then writes the port, so the file alone is not enough. */
function port(home) {
  try { return fs.readFileSync(path.join(home, "port"), "utf8").trim(); } catch { return ""; }
}

module.exports = { engines, launch, playwright, port };
