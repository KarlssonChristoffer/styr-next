import { expect, test } from "vitest";
import { expandCopy } from "./pictureCopy";

async function compressed(text: string) {
  const stream = new Blob([text]).stream().pipeThrough(new CompressionStream("gzip"));
  const bytes = new Uint8Array(await new Response(stream).arrayBuffer());
  return { gzip: btoa(String.fromCharCode(...bytes)) };
}

test("a broken or oversized private picture leaves other attachments readable", async () => {
  const oversized = await compressed("A".repeat(4 * Math.ceil(5 * 1024 * 1024 / 3) + 4));
  const images = [{ data: { gzip: "!" } }, { data: oversized }, { data: await compressed("YWJj") }];
  await expandCopy(images);
  expect(images).toEqual([{ data: { gzip: "!" } }, { data: oversized }, { data: "YWJj" }]);
});
