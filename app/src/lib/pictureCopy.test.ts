import { afterEach, expect, test, vi } from "vitest";
import { expandCopy, prepareCopy, privateCopy } from "./pictureCopy";

const limit = 5 * 1024 * 1024;
afterEach(() => vi.unstubAllGlobals());

function store(room = Infinity) {
  const values = new Map<string, string>();
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => values.get(key) ?? null,
    setItem(key: string, value: string) {
      if (value.length > room) throw new Error("full");
      values.set(key, value);
    },
  });
  return values;
}
function base64(bytes: Uint8Array) {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return btoa(binary);
}
function noise(size: number) {
  const bytes = new Uint8Array(size);
  let n = 7;
  for (let i = 0; i < size; i++) bytes[i] = (n = Math.imul(n, 1103515245) + 12345 >>> 0) >> 16;
  return base64(bytes);
}
async function saved(data: string, values: Map<string, string>) {
  await prepareCopy(data);
  expect(privateCopy("a", { text: "t", images: [{ media: "image/gif", data }] }, () => "id")).toBe(true);
  return JSON.parse(values.get("a")!);
}

test.each([1, 2, 3, 14, 15, 16, 8191, limit - 1, limit])("a private copy of %i bytes comes back exactly", async size => {
  const values = store();
  const data = noise(size);
  const { text, images } = await saved(data, values);
  // Two units per picture unit would not fit beside the text of other threads.
  expect(values.get("a")!.length).toBeLessThan(size * 8 / 15 + 200);
  await expandCopy(images);
  expect(text).toBe("t");
  expect(images[0].data === data).toBe(true);
});

test("a compressible picture takes little room and comes back exactly", async () => {
  const values = store();
  const data = base64(new Uint8Array(limit).fill(9));
  const { images } = await saved(data, values);
  expect(values.get("a")!.length).toBeLessThan(20_000);
  await expandCopy(images);
  expect(images[0].data === data).toBe(true);
});

test("a private copy never takes the last room or replaces the previous record", async () => {
  const data = noise(limit);
  const values = store(3_000_000);
  values.set("a", "earlier");
  await prepareCopy(data);
  expect(privateCopy("a", { images: [{ data }] }, () => "id")).toBe(false);
  expect(values.get("a")).toBe("earlier");
});

test("a broken or oversized private picture leaves other attachments readable", async () => {
  const values = store();
  const good = (await saved(noise(100), values)).images[0].data;
  const archive = new Blob([new Uint8Array(limit + 1)]).stream().pipeThrough(new CompressionStream("gzip"));
  const bomb = base64(new Uint8Array(await new Response(archive).arrayBuffer()));
  // Store the archive as is, then claim that it is a compressed picture.
  vi.stubGlobal("CompressionStream", undefined);
  const oversized = (await saved(bomb, values)).images[0].data;
  expect(oversized.packed.gzip).toBeUndefined();
  const images = [{ data: { packed: { units: "!", size: 1 } } }, { data: { packed: { ...good.packed, size: limit + 1 } } },
    { data: { packed: { ...oversized.packed, gzip: true } } }, { data: good }];
  await expandCopy(images);
  expect(images.slice(0, 3).every(i => typeof i.data === "object")).toBe(true);
  expect(images[3].data).toBe(noise(100));
});
