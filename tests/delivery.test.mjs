import { readFileSync } from "node:fs";
import assert from "node:assert/strict";
import test from "node:test";

test("the window job includes build dependencies in npm audit", () => {
  const workflow = readFileSync(new URL("../.github/workflows/styr.yml", import.meta.url), "utf8");
  const job = workflow.match(/^  window:\s*\n[\s\S]*?(?=^  \w)/m)?.[0];
  assert.ok(job && /^ +- run: npm audit --prefix app --include=dev --audit-level=high$/m.test(job));
});
