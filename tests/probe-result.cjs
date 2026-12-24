// Keep single-file runs readable. The workshop verifier requires both identifiers.
module.exports = (probe, engine) => {
  const { PROBE_SHA, PROBE_RUN } = process.env;
  if (PROBE_SHA && PROBE_RUN) console.log("PROBE_OK", probe, engine, PROBE_SHA, PROBE_RUN);
  else console.log("PROBE_OK", probe, engine);
};
