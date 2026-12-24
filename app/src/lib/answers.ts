import type { Begun } from "./drafts.svelte";
import type { AskItem } from "./types";

export interface Question {
  question: string;
  header?: string;
  multiSelect?: boolean;
  options: { label: string; description?: string }[];
}

/** How far the user has come with the questions in one request. Every window reads it from the same saved answers. */
export function progress(ask: AskItem, saved?: Begun) {
  const questions: Question[] = ask.what === "question" ? (ask.input.questions ?? []) : [];
  const given = { ...saved?.given };
  // An older window saves a full set without saying that it was sent.
  const whole = questions.length > 0 && questions.every(q => q.question in given);
  /** The question whose answer completed the set. The set is on its way until the server has said what became of it. */
  const sent = saved?.sent ?? (whole ? questions.at(-1)!.question : undefined);
  if (sent !== undefined) delete given[sent];
  return { questions, given, sent, at: Math.max(0, questions.findIndex(q => !(q.question in given))) };
}
