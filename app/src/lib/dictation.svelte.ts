import type { Recording, SpeechSource, Trouble } from "./speech";

export type Phase = "ready" | "starting" | "listening" | "working" | Trouble;

/**
 * Asks for the microphone. `go` runs once no other window has it, and the result gives it back or takes the question back.
 * Only one window may have it open.
 */
export type Turn = (go: () => void) => () => void;

/** How long keys meant for the microphone are still kept from everything else, after it ended on its own. As the question card. */
export const GRACE = 400;

/** One draft's dictation, also while its message box is not on the screen: what the microphone is doing, and the words on their way to the box. */
export class Dictation {
  phase = $state<Phase>("ready");
  /** The phrase being spoken, before it is finished. Shown, but not in the box yet. */
  guess = $state("");
  /** Finished phrases the box cannot take right now. */
  waiting = $state<string[]>([]);
  // Not derived state: that stops following along when the message box that first asked for it is gone.
  /** The microphone is open or opening. */
  get on() {
    return this.phase === "starting" || this.phase === "listening";
  }
  /** Words can still come, so the message is not whole and must not be sent. */
  get busy() {
    return this.on || this.phase === "working" || this.waiting.length > 0;
  }
  /** When the last word had come. */
  ended = -Infinity;
  /** What has been said but is not in the box yet. */
  get unplaced() {
    return [...this.waiting, this.guess].filter((words) => words.trim()).join(" ");
  }
  /** Puts a finished phrase in the box. False when it has to wait. */
  place: (words: string) => boolean = () => false;
  #source: SpeechSource;
  #turn: Turn;
  #release: (() => void) | undefined;
  #recording: Recording | undefined;
  /** Goes up when a recording ends, so that nothing from it reaches the next one. */
  #take = 0;

  constructor(source: SpeechSource, turn: Turn = (go) => (go(), () => {})) {
    this.#source = source;
    this.#turn = turn;
  }

  start() {
    if (this.on || this.phase === "working") return;
    const take = ++this.#take;
    const mine = () => take === this.#take;
    this.phase = "starting";
    this.guess = "";
    const release = this.#turn(() => {
      if (mine()) this.#open(mine);
    });
    if (mine() && this.on) this.#release = release;
    else release();
  }

  #open(mine: () => boolean) {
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
        closed: () => {
          if (mine()) this.stop();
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
    this.#free();
  }

  /** Closes the microphone at once, and nothing more comes. Also takes away a message about what went wrong. */
  cancel() {
    this.#end("ready", true);
  }

  /** The button. `clicks` is how many the mouse has made in a row, and 0 from the keyboard. */
  press(clicks: number, focus: () => void) {
    if (this.on) this.stop();
    else if (this.phase !== "working") {
      // The words go where the cursor is, and wait while the focus is on a button.
      focus();
      this.start();
    }
    // The second half of a double click meant to stop must not throw the words away.
    else if (clicks < 2) this.cancel();
  }

  flush() {
    if (!this.waiting.length) return;
    while (this.waiting.length && this.place(this.waiting[0])) this.waiting.shift();
    if (!this.busy) this.ended = performance.now();
  }

  /** Everything the user can read here but not in the draft, when the window goes away. Nothing more comes. */
  leave() {
    const rest = this.unplaced;
    this.waiting = [];
    this.cancel();
    return rest;
  }

  #free() {
    this.#release?.();
    this.#release = undefined;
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
    if (this.on || this.phase === "working") this.ended = performance.now();
    this.phase = phase;
    this.guess = "";
    if (close) recording?.cancel();
    this.#free();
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
