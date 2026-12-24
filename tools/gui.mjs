// Shows a change to Styr's window while it is being made, with a pretend agent and scratch data. See docs/GUI.md.
//   node tools/gui.mjs          start, and print one address to open
//   node tools/gui.mjs check    prove that a finished change still works, and take pictures before and after
const [major, minor] = process.versions.node.split(".").map(Number);
if (major < 20 || (major === 20 && minor < 19) || (major === 22 && minor < 12)) {
  console.error(`Node ${process.versions.node} is too old. Install Node 22.12 or later from https://nodejs.org and open a new terminal.`);
  process.exit(1);
}
const [command = "start", ...rest] = process.argv.slice(2);
const commands = { start: "./gui/start.mjs", check: "./gui/check.mjs" };
if (!Object.hasOwn(commands, command)) {
  console.error(`Unknown command "${command}". Use: node tools/gui.mjs, or: node tools/gui.mjs check`);
  process.exit(2);
}
try {
  const { default: run } = await import(commands[command]);
  await run(rest);
} catch (error) {
  // A known problem has a message made for the reader. Anything else is a fault here, and needs its place.
  console.error(`\n${error.friendly ? error.message : error.stack}`);
  process.exit(1);
}
