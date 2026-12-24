import { afterEach, beforeEach } from "vitest";
// Pay for the cold transform during collection, before a test's timeout starts.
import "./styr.svelte";

// These window tests run sequentially and reset modules between simulated reloads.
// Vitest signals a timeout but cannot cancel a pending dynamic import.
let current: AbortSignal | undefined;
beforeEach(({ signal }) => { current = signal; });
afterEach(() => { current = undefined; });

export async function duringTest<T>(pending: Promise<T>): Promise<T> {
  const owner = current;
  const value = await pending;
  if (!owner || owner.aborted || owner !== current) throw new Error("This test has already ended");
  return value;
}
