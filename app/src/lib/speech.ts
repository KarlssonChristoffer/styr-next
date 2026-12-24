/** What dictation needs from whatever turns speech into text. No sound passes here, only words. */

/** Why no words are coming. */
export type Trouble = "failed" | "no-microphone" | "refused";

export interface Hearing {
  /** The microphone is open. Until this comes, nothing says that Styr listens. */
  listening(): void;
  /** The words so far in the phrase being spoken. Each guess takes the place of the one before it. */
  guess(words: string): void;
  /** A finished phrase, never changed afterwards. */
  words(words: string): void;
  /** The microphone closed by itself, as when it is unplugged. Words may still come, and then `done` or `fail`. */
  closed(): void;
  /** Nothing more will come. */
  done(): void;
  fail(why: Trouble): void;
}

export interface Recording {
  /** Closes the microphone before returning. What was already said may still come as words, and then `done`. */
  stop(): void;
  /** Closes the microphone before returning and drops the rest. */
  cancel(): void;
}

export interface SpeechSource {
  /** It can be used on this computer, now. */
  readonly works: boolean;
  /** Finds out whether it does. */
  look?(): void;
  start(on: Hearing): Recording;
}
