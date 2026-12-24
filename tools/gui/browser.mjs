// A browser for the checks. Playwright is not a part of Styr, so it is used where it is already installed.
import { createRequire } from "node:module";
import { trouble } from "./servers.mjs";

const require = createRequire(import.meta.url);

/** Chrome, by the same rules as the other browser tests. On a computer without it, Edge, which is built on the same engine. */
export async function chrome() {
  const { playwright } = require("../../tests/setup.cjs");
  let chromium;
  try {
    ({ chromium } = playwright());
  } catch {
    throw trouble(`Playwright is missing, and the pictures and checks need it. It is not a part of Styr, so put it in a folder outside this one:

  npm install --prefix <a folder outside the repository> playwright-core

Then set NODE_PATH to that folder's node_modules and run the same command again.`);
  }
  const failed = [];
  for (const channel of ["chrome", "msedge"]) {
    try { return await chromium.launch({ channel }); } catch (error) { failed.push(`${channel}: ${error.message.split("\n")[0]}`); }
  }
  throw trouble(`Neither Chrome nor Edge could be started.\n${failed.join("\n")}`);
}
