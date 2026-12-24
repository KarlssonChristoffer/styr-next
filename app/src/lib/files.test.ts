import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { files } from "./files.svelte";
import { styr } from "./styr.svelte";

const shown = { kind: "text", path: "docs/plan.md", folder: "/p/docs", size: 6, modified: 5, stamp: "1", text: "hello\n" };
const call = vi.spyOn(styr, "call");
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  files.close();
  files.again();
  call.mockReset();
  vi.useRealTimers();
});

test("names from many replies are asked about together, each once", async () => {
  call.mockResolvedValue({ found: ["a.md"] });
  const asked = [files.exist("t", ["a.md", "b.md"]), files.exist("t", ["a.md"])];
  await vi.advanceTimersByTimeAsync(100);
  expect((await Promise.all(asked)).map((s) => [...s])).toEqual([["a.md"], ["a.md"]]);
  expect(call.mock.calls).toEqual([["POST", "/api/threads/t/named", { names: ["a.md", "b.md"] }]]);
});

test("more names than the server takes go in several questions", async () => {
  call.mockImplementation(async (_m, _p, body) => ({ found: (body as { names: string[] }).names }));
  const asked = files.exist("t", Array.from({ length: 450 }, (_, i) => `${i}.md`));
  await vi.advanceTimersByTimeAsync(100);
  expect((await asked).size).toBe(450);
  expect(call.mock.calls.map((c) => (c[2] as { names: string[] }).names.length)).toEqual([200, 200, 50]);
});

test("an older server is asked once, and again after a new connection", async () => {
  call.mockRejectedValue(new Error("Styr returned 404"));
  const ask = async () => {
    const asked = files.exist("t", ["a.md"]);
    await vi.advanceTimersByTimeAsync(100);
    return (await asked).size;
  };
  expect([await ask(), await ask()]).toEqual([0, 0]);
  expect(call).toHaveBeenCalledTimes(1);
  files.again();
  call.mockResolvedValue({ found: ["a.md"] });
  expect(await ask()).toBe(1);
});

test("an answer for a closed or another file is not shown", async () => {
  let first!: (v: unknown) => void;
  call.mockReturnValueOnce(new Promise((ok) => (first = ok)));
  void files.open("t", { name: "slow.md" });
  call.mockResolvedValueOnce(shown);
  await files.open("t", { name: "docs/plan.md" });
  first({ ...shown, path: "slow.md" });
  await vi.advanceTimersByTimeAsync(0);
  expect(files.view?.file?.path).toBe("docs/plan.md");
});

test("a change, a loss and a return are told, and the text stays", async () => {
  call.mockResolvedValueOnce(shown);
  await files.open("t", { name: "docs/plan.md" });
  const after = async (facts: object | Error) => {
    if (facts instanceof Error) call.mockRejectedValueOnce(facts);
    else call.mockResolvedValueOnce(facts);
    await files.look();
    return [files.view?.now, files.view?.file?.text];
  };
  expect(await after({ ...shown, text: undefined })).toEqual(["same", "hello\n"]);
  expect(await after({ ...shown, stamp: "2" })).toEqual(["changed", "hello\n"]);
  expect(await after({ kind: "gone" })).toEqual(["gone", "hello\n"]);
  expect(await after(new Error("Styr is not responding"))).toEqual(["unknown", "hello\n"]);
  expect(await after(shown)).toEqual(["same", "hello\n"]);
});

test("what may be a secret is only asked for after a yes", async () => {
  call.mockResolvedValueOnce({ ...shown, kind: "secret", text: undefined });
  await files.open("t", { name: ".env" });
  expect(files.view?.file?.kind).toBe("secret");
  expect(call.mock.calls[0][1]).toBe("/api/threads/t/file?name=.env");
  call.mockResolvedValueOnce(shown);
  await files.read(true);
  expect(call.mock.calls[1][1]).toBe("/api/threads/t/file?name=.env&secret=true");
  // The new version of a file the user has said yes to.
  call.mockResolvedValueOnce(shown);
  await files.read();
  expect(call.mock.calls[2][1]).toContain("secret=true");
});

test("a refusal and an older server are told in the view", async () => {
  call.mockRejectedValueOnce(new Error("Styr only opens files inside this thread's folder."));
  await files.open("t", { name: "../a" });
  expect(files.view).toMatchObject({ file: null, error: "Styr only opens files inside this thread's folder." });
});
