/** Cuts sound into phrases where the speaker pauses, since the words come one phrase at a time. */

/** Samples a second. The model wants exactly this. */
export const RATE = 16_000;
/** Samples in one piece from the microphone, 64 milliseconds. */
export const PIECE = 1024;
const pieces = (seconds: number) => Math.round((seconds * RATE) / PIECE);

const PAUSE = pieces(0.9);
/** Kept from before the first loud piece and after the last, since words begin and end softly. */
const EDGE = pieces(0.35);
/** The model takes half a minute at once, and the server no more. */
const MOST = pieces(25);
/** Where to look for a gap when somebody speaks for longer than that. */
const TAIL = pieces(6);
/** The quietest piece in this long is how the room sounds. Even fast speech has a gap in it. */
const MEMORY = pieces(8);

export class Phrases {
  #kept: { sound: Float32Array; level: number; loud: boolean }[] = [];
  #levels: number[] = [];

  /** Takes the next piece. Gives a phrase when one has just ended. */
  add(sound: Float32Array): Int16Array<ArrayBuffer> | undefined {
    const level = Math.sqrt(sound.reduce((sum, x) => sum + x * x, 0) / sound.length);
    this.#levels.push(level);
    if (this.#levels.length > MEMORY) this.#levels.shift();
    // Between the two limits the room decides. Something this loud always counts, also when it is all there has been so far.
    const loud = level > Math.min(0.02, Math.max(0.004, 3 * Math.min(...this.#levels)));
    // The microphone uses its piece again.
    this.#kept.push({ sound: sound.slice(), level, loud });
    const kept = this.#kept;
    const last = kept.findLastIndex((p) => p.loud);
    if (last < 0) kept.splice(0, kept.length - EDGE);
    else if (kept.length - 1 - last >= PAUSE) {
      const phrase = this.end();
      // The next phrase may begin at once, and softly.
      this.#kept = kept.slice(-EDGE);
      return phrase;
    } else if (kept.length >= MOST) {
      const from = MOST - TAIL;
      const tail = kept.slice(from).map((p) => p.level);
      const rest = kept.splice(from + tail.lastIndexOf(Math.min(...tail)));
      const phrase = this.end();
      this.#kept = rest;
      return phrase;
    }
  }

  /** What is left when the microphone closes. Nothing if nobody spoke. */
  end(): Int16Array<ArrayBuffer> | undefined {
    const all = this.#kept;
    this.#kept = [];
    // A key press or a click is over within a piece, and the model would make a word of it. The shortest words are longer.
    if (!all.some((p, i) => p.loud && all[i + 1]?.loud)) return;
    const kept = all.slice(0, all.findLastIndex((p) => p.loud) + 1 + EDGE);
    const phrase = new Int16Array(kept.reduce((n, p) => n + p.sound.length, 0));
    let at = 0;
    for (const { sound } of kept) for (const x of sound) phrase[at++] = Math.max(-1, Math.min(1, x)) * 32767;
    return phrase;
  }
}
