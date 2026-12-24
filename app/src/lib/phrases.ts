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
  #kept: { sound: Float32Array; level: number }[] = [];
  #levels: number[] = [];
  /** Loud pieces in the phrase, and quiet ones since the last of them. */
  #loud = 0;
  #quiet = 0;

  /** Takes the next piece. Gives a phrase when one has just ended. */
  add(sound: Float32Array): Int16Array<ArrayBuffer> | undefined {
    const level = Math.sqrt(sound.reduce((sum, x) => sum + x * x, 0) / sound.length);
    this.#levels.push(level);
    if (this.#levels.length > MEMORY) this.#levels.shift();
    // Between the two limits the room decides. Something this loud always counts, also when it is all there has been so far.
    const loud = level > Math.min(0.02, Math.max(0.004, 3 * Math.min(...this.#levels)));
    // The microphone uses its piece again.
    this.#kept.push({ sound: sound.slice(), level });
    if (loud) {
      this.#loud++;
      this.#quiet = 0;
    } else this.#quiet++;
    if (!this.#loud) {
      if (this.#kept.length > EDGE) this.#kept.shift();
    } else if (this.#quiet >= PAUSE) return this.end();
    else if (this.#kept.length >= MOST) {
      const from = MOST - TAIL;
      const tail = this.#kept.slice(from).map((p) => p.level);
      const rest = this.#kept.splice(from + tail.lastIndexOf(Math.min(...tail)));
      const phrase = this.end();
      this.#kept = rest;
      // What is left is the middle of a sentence.
      this.#loud = 1;
      return phrase;
    }
  }

  /** What is left when the microphone closes. Nothing if nobody spoke. */
  end(): Int16Array<ArrayBuffer> | undefined {
    const kept = this.#kept.slice(0, this.#kept.length - Math.max(0, this.#quiet - EDGE));
    const spoken = this.#loud > 0;
    this.#kept = [];
    this.#loud = this.#quiet = 0;
    if (!spoken) return;
    const all = new Int16Array(kept.reduce((n, p) => n + p.sound.length, 0));
    let at = 0;
    for (const { sound } of kept) for (const x of sound) all[at++] = Math.max(-1, Math.min(1, x)) * 32767;
    return all;
  }
}
