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
    return await (name === "chrome" ? chromium.launch({ channel: "chrome" }) : { firefox, webkit }[name].launch());
  } catch (error) {
    console.error(`Could not start ${name}: ${error.message}`);
    throw Error(`Could not start ${name}`);
  }
}

/** Empty until styrd can be reached. It creates the file first and then writes the port, so the file alone is not enough. */
function port(home) {
  try { return fs.readFileSync(path.join(home, "port"), "utf8").trim(); } catch { return ""; }
}

module.exports = { engines, launch, playwright, port };
