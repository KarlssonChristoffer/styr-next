import { expect, test } from "vitest";
import { duringTest } from "./test-window";

test("a late module cannot resume a test after teardown", ({ onTestFinished }) => {
  let release!: () => void;
  const pending = new Promise<void>(resolve => { release = resolve; });
  const result = duringTest(pending);
  onTestFinished(async () => {
    release();
    await expect(result).rejects.toThrow("This test has already ended");
  });
});

test("a failed load keeps its original error", async () => {
  const error = new Error("module failed");
  await expect(duringTest(Promise.reject(error))).rejects.toBe(error);
});
