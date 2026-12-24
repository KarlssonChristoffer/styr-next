import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

test("CI audits build dependencies before packaging", () => {
  const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8");
  assert.match(workflow, /^ +- run: npm audit --prefix app --include=dev --audit-level=high$/m);
});
