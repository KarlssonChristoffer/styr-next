// Validate the full invocation before starting any server or browser.
const modes = ["--withdrawn-id", "--replacement", "--outbox", "--tab-pictures", "--large",
  "--revision", "--close", "--drafts", "--first", "--response", "--decisions", "--narrow"];

module.exports = function select(args, { ENGINE, ROUNDS }) {
  if (args.length > 1 || (args.length && !modes.includes(args[0]))) return null;
  const mode = args[0] ?? "";
  const engines = mode === "--response" ? ["chrome"] : ["chrome", "webkit", "firefox"];
  if (ENGINE !== undefined && !engines.includes(ENGINE)) return null;
  if (["--revision", "--close"].includes(mode) && ROUNDS !== undefined &&
      (!/^[1-9][0-9]*$/.test(ROUNDS) || !Number.isSafeInteger(Number(ROUNDS)))) return null;
  return { mode, engines: ENGINE === undefined ? engines : [ENGINE] };
};

module.exports.modes = modes;
module.exports.usage = `Usage: node tests/withdraw-recovery.test.cjs [${modes.join("|")}]
ENGINE must be chrome, webkit or firefox when set. --response requires Chrome.
ROUNDS must be a positive integer for --revision and --close.`;
