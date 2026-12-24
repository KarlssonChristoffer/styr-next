import type { Environment } from "vitest/runtime";

/** Tests run Svelte as the window does. As a server would, state is plain objects, and that hides mistakes. */
export default <Environment>{
  name: "window",
  viteEnvironment: "client",
  setup(global) {
    const kept = new Map<string, string>();
    global.localStorage = { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => kept.set(k, v), removeItem: (k: string) => kept.delete(k) };
    return { teardown() {} };
  },
};
