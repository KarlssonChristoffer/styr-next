// A tab can be duplicated while neither document is running, and nothing
// tells the original. Bytes inside session storage follow every duplicate,
// so no tab has to guess whether another one still needs them. Pack before
// pagehide, which cannot await compression.
const limit = 5 * 1024 * 1024;
type Packed = { units: string; size: number; gzip?: true };
const prepared = new Map<string, Promise<void>>();
const ready = new Map<string, Packed>();

// Storage quotas count UTF-16 units. Put 15 bits in each, above the controls
// and quotes JSON would escape and below the surrogates.
const base = 0x100;
const unitsFor = (size: number) => Math.ceil(size * 8 / 15);

function text(length: number, at: (start: number, end: number) => ArrayLike<number>) {
  const parts = [];
  for (let i = 0; i < length; i += 8192) parts.push(String.fromCharCode.apply(null, at(i, i + 8192) as number[]));
  return parts.join("");
}

function encode(bytes: Uint8Array) {
  const units = new Uint16Array(unitsFor(bytes.length));
  let held = 0, bits = 0, n = 0;
  for (let i = 0; i < bytes.length; i++) {
    held = held << 8 | bytes[i];
    bits += 8;
    if (bits < 15) continue;
    bits -= 15;
    units[n++] = base + (held >> bits);
    held &= (1 << bits) - 1;
  }
  if (bits) units[n] = base + (held << (15 - bits));
  return text(units.length, (a, b) => units.subarray(a, b));
}

function decode({ units, size }: Packed) {
  if (typeof units !== "string" || !Number.isInteger(size) || size < 0 || size > limit || units.length !== unitsFor(size)) {
    throw new Error("Damaged picture");
  }
  const bytes = new Uint8Array(size);
  let held = 0, bits = 0, n = 0;
  for (let i = 0; i < units.length; i++) {
    const unit = units.charCodeAt(i) - base;
    if (unit < 0 || unit > 0x7fff) throw new Error("Damaged picture");
    held = held << 15 | unit;
    bits += 15;
    while (bits >= 8 && n < size) {
      bits -= 8;
      bytes[n++] = held >> bits;
      held &= (1 << bits) - 1;
    }
  }
  return bytes;
}

const toBase64 = (bytes: Uint8Array) => btoa(text(bytes.length, (a, b) => bytes.subarray(a, b)));

// Bound output even for damaged records.
async function read(stream: ReadableStream<Uint8Array>) {
  const reader = stream.getReader();
  const bytes = new Uint8Array(limit);
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return bytes.slice(0, size);
    if (size + value.length > limit) {
      await reader.cancel();
      throw new Error("Oversized picture");
    }
    bytes.set(value, size);
    size += value.length;
  }
}

async function prepare(data: string) {
  try {
    const binary = atob(data);
    // Only pack what comes back as exactly the same characters.
    if (binary.length > limit || btoa(binary) !== data) return;
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < bytes.length; i++) bytes[i] = binary.charCodeAt(i);
    let small;
    try {
      small = await read(new Blob([bytes]).stream().pipeThrough(new CompressionStream("gzip")));
    } catch {
      // Packing alone already takes less room than base64.
    }
    ready.set(data, small && small.length < bytes.length * 0.9 ?
      { units: encode(small), size: small.length, gzip: true } : { units: encode(bytes), size: bytes.length });
  } catch {
    // Shared references remain available when packing fails.
  }
}

export function prepareCopy(data: string) {
  let work = prepared.get(data);
  if (!work) prepared.set(data, work = prepare(data));
  return work;
}

export const isPrepared = (data: string) => ready.has(data);

// Leave room for the text of other threads.
const spare = " ".repeat(256 * 1024);

export function privateCopy(key: string, value: object, picture: (data: string) => string | undefined) {
  let found = false;
  const raw = JSON.stringify(value, (k, v) => {
    const packed = k === "data" && ready.get(v);
    if (!packed) return v;
    found = true;
    return { picture: picture(v), packed };
  });
  if (!found) return false;
  const old = sessionStorage.getItem(key);
  try {
    // Trailing spaces are valid JSON if this stops halfway. A keystroke in
    // an existing copy does not need the check again.
    if (raw.length > (old?.length ?? 0) + 4096) sessionStorage.setItem(key, raw + spare);
    sessionStorage.setItem(key, raw);
    return true;
  } catch {
    return false;
  }
}

export async function expandCopy(images: unknown[]) {
  for (const image of images) {
    if (!image || typeof image !== "object" || !("data" in image)) continue;
    const field = image.data;
    if (!field || typeof field !== "object" || !("packed" in field)) continue;
    try {
      const packed = field.packed as Packed;
      let bytes = decode(packed);
      if (packed.gzip) bytes = await read(new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip")));
      const data = toBase64(bytes);
      ready.set(data, packed);
      prepared.set(data, Promise.resolve());
      image.data = data;
    } catch {
      // The recovery view reports the unavailable image and keeps the text.
    }
  }
}
