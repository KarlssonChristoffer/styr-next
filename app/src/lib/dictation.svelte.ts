import type { Recording, SpeechSource, Trouble } from "./speech";

export type Phase = "ready" | "starting" | "listening" | "working" | Trouble;

/** One message box's dictation: what the microphone is doing, and the words on their way to the box. */
export class Dictation {
  phase = $state<Phase>("ready");
  /** The phrase being spoken, before it is finished. Shown, but not in the box yet. */
  guess = $state("");
  /** Finished phrases the box cannot take right now. */
  waiting = $state<string[]>([]);
  /** The microphone is open or opening. */
  readonly on = $derived(this.phase === "starting" || this.phase === "listening");
  /** Words can still come, so the message is not whole and must not be sent. */
  readonly busy = $derived(this.on || this.phase === "working" || this.waiting.length > 0);
  /** Puts a finished phrase in the box. False when it has to wait. */
  place: (words: string) => boolean = () => false;
  #source: SpeechSource;
  #recording: Recording | undefined;
  /** Goes up when a recording ends, so that nothing from it reaches the next one. */
  #take = 0;

  constructor(source: SpeechSource) {
    this.#source = source;
  }

  start() {
    if (this.on || this.phase === "working") return;
    const take = ++this.#take;
    const mine = () => take === this.#take;
    this.phase = "starting";
    this.guess = "";
    try {
      const recording = this.#source.start({
        listening: () => {
          if (mine() && this.phase === "starting") this.phase = "listening";
        },
        guess: (words) => {
          if (mine()) this.guess = words;
        },
        words: (words) => {
          if (!mine()) return;
          this.guess = "";
          this.#accept(words);
        },
        done: () => {
          if (mine()) this.#end("ready");
        },
        fail: (why) => {
          if (!mine()) return;
          const { guess } = this;
          this.#end(why, true);
          this.#accept(guess);
        },
      });
      if (mine()) this.#recording = recording;
      else recording.cancel();
    } catch {
      if (mine()) this.#end("failed");
    }
  }

  /** Closes the microphone at once. What was already said still comes. */
  stop() {
    if (this.phase === "starting") return this.cancel();
    if (this.phase !== "listening") return;
    this.phase = "working";
    this.#recording?.stop();
  }

  /** Closes the microphone at once, and nothing more comes. Also takes away a message about what went wrong. */
  cancel() {
    this.#end("ready", true);
  }

  /** The button. `clicks` is how many the mouse has made in a row, and 0 from the keyboard. */
  press(clicks: number, focus: () => void) {
    if (this.on) this.stop();
    else if (this.phase !== "working") {
      // With the mouse, the words go where the user now looks. With the keyboard, the same key has to stop it.
      if (clicks) focus();
      this.start();
    }
    // The second half of a double click meant to stop must not throw the words away.
    else if (clicks < 2) this.cancel();
  }

  flush() {
    while (this.waiting.length && this.place(this.waiting[0])) this.waiting.shift();
  }

  #accept(words: string) {
    if (!words.trim()) return;
    this.waiting.push(words);
    this.flush();
  }

  #end(phase: Phase, close = false) {
    const recording = this.#recording;
    this.#take++;
    this.#recording = undefined;
    this.phase = phase;
    this.guess = "";
    if (close) recording?.cancel();
  }
}

/** The words with the spaces they need between what is before and after them. */
export function joined(before: string, words: string, after: string) {
  const said = words.replace(/\s+/g, " ").trim();
  if (!said) return "";
  const lead = before && !/[\s([{“‘]$/.test(before) && !/^[.,;:!?…)\]}%]/.test(said) ? " " : "";
  const tail = after && !/^[\s.,;:!?…)\]}”’]/.test(after) ? " " : "";
  return lead + said + tail;
}
