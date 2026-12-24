// A tab can be duplicated while neither document is running. When the box
// is already recovering another edit, try to keep the second image private
// too. Prepare it before pagehide, which cannot await compression.
const compressed = new Map<string, string>();

export async function prepareCopy(data: string) {
  if (typeof CompressionStream === "undefined" || compressed.has(data)) return;
  try {
    const stream = new Blob([data]).stream().pipeThrough(new CompressionStream("gzip"));
    const blob = await new Response(stream).blob();
    if (blob.size * 4 / 3 >= data.length) return;
    const encoded = await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result).split(",")[1]);
      reader.onerror = reader.onabort = reject;
      reader.readAsDataURL(blob);
    });
    compressed.set(data, encoded);
  } catch {
    // Shared references remain available when compression fails.
  }
}

export function privateCopy(key: string, value: object) {
  if (!key.includes(":copy:") || !compressed.size) return false;
  try {
    const raw = JSON.stringify(value, (k, v) => {
      const gzip = k === "data" && compressed.get(v);
      return gzip ? { gzip } : v;
    });
    sessionStorage.setItem(key, raw);
    return true;
  } catch {
    return false;
  }
}

// Only expand private, non-sendable copies. Bound output to the base64
// length of the largest accepted attachment, even for damaged records.
export async function expandCopy(images: unknown[]) {
  for (const image of images) {
    if (!image || typeof image !== "object" || !("data" in image)) continue;
    const field = image.data;
    if (!field || typeof field !== "object" || !("gzip" in field) || typeof field.gzip !== "string") continue;
    try {
      const bytes = Uint8Array.from(atob(field.gzip), c => c.charCodeAt(0));
      const reader = new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip")).getReader();
      const chunks = [];
      let size = 0;
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        size += value.length;
        if (size > 4 * Math.ceil(5 * 1024 * 1024 / 3)) {
          await reader.cancel();
          throw new Error("Oversized picture");
        }
        chunks.push(value);
      }
      const data = await new Blob(chunks).text();
      if (data.length && /^[A-Za-z0-9+/]+={0,2}$/.test(data)) image.data = data;
    } catch {
      // The recovery view reports the unavailable image and keeps the text.
    }
  }
}
