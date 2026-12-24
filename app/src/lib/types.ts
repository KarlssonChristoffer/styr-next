/** What the server sends. Mirrors `server/src/model.rs`. */
import type { Undoing } from "./undo.svelte";

export type State = "idle" | "working" | "needs_you" | "failed";
export type Json = any;

export interface Activity {
  phase: "starting" | "waiting" | "thinking" | "writing" | "tool" | "compacting" | "retrying" | "stopping";
  since: number;
  tool?: Json;
}

/** The plan's usage limit stopped the last turn. */
export interface Limit {
  /** When it opens, in milliseconds. Null when Claude Code did not say. */
  at: number | null;
  which: string | null;
  /** Continuing would use paid extra usage. */
  paid: boolean;
  /** The user chose that Styr continues when it opens. */
  wait: boolean;
  rounds: number;
  /** Messages written meanwhile, by uuid. They are sent then. */
  held: string[];
}

export interface Thread {
  id: string;
  title: string;
  cwd: string;
  /** Claude Code's id of the conversation, once it has begun. */
  session?: string | null;
  model: string | null;
  mode: string | null;
  model_now: string | null;
  mode_now: string | null;
  state: State;
  activity: Activity | null;
  created: number;
  updated: number;
  archived: boolean;
  unread: boolean;
  /** What it waits for. */
  wants?: { what: "permission" | "question" | "plan"; tool: string; text: string } | null;
  /** Why the last turn failed. */
  error?: string | null;
  /** The question the last answer ended with. */
  question?: string | null;
  /** Messages the agent never read. */
  unsent?: number;
  limit?: Limit | null;
  /** The agent rests, but something it started still runs. */
  background?: boolean;
  branch: string | null;
  /** Only `url` until GitHub has been asked. */
  pr: { url: string; number?: number; title?: string; state?: string; isDraft?: boolean; checks?: "running" | "passed" | "failed" | null } | null;
}

/** One the user has had in a folder outside Styr. */
export interface Conversation {
  id: string;
  /** What the user first wrote, cut. Null when it could not be found. */
  words: string | null;
  started: number | null;
  updated: number;
  /** The thread that already goes on with it. */
  thread: string | null;
}

interface Base {
  id: number;
  ts: number;
}
export interface UserItem extends Base {
  kind: "user";
  uuid: string;
  text: string;
  images: number[];
  status: "sending" | "queued" | "read" | "failed" | "uncertain";
}
export interface TextItem extends Base {
  kind: "text";
  text: string;
  done: boolean;
}
export interface ToolItem extends Base {
  kind: "tool";
  tool_id: string;
  outcome_unknown?: boolean;
  name: string;
  input: Json;
  output: string;
  status: "running" | "ok" | "failed" | "stopped";
  ended: number | null;
  inside: Json | null;
  steps: number;
  images: number[];
}
export interface AskItem extends Base {
  kind: "ask";
  request: string;
  tool_id: string | null;
  what: "permission" | "question" | "plan";
  tool: string;
  input: Json;
  rules: Json[];
  reason: string | null;
  status: "open" | "allowed" | "denied" | "answered" | "gone";
  answer: { choice: string; message: string | null; answers: Record<string, string> | null } | null;
}
export interface NoteItem extends Base {
  kind: "note";
  text: string;
}
export interface TurnItem extends Base {
  kind: "turn";
  ms: number;
  result: "done" | "stopped" | "interrupted" | "failed";
  error: string | null;
}
export type Item = UserItem | TextItem | ToolItem | AskItem | NoteItem | TurnItem;

export interface Model {
  value: string;
  displayName: string;
  description: string;
}
export interface Command {
  name: string;
  description: string;
}
export interface Engine {
  models: Model[] | null;
  commands: Command[] | null;
  mode: string | null;
}

export type News =
  | { t: "hello" | "beat" }
  | { t: "engine"; data: Engine }
  | { t: "limit"; data: Json }
  | { t: "thread"; thread: string; rev: number; data: Thread; undo?: Undoing }
  | { t: "item"; thread: string; rev: number; item: Item }
  | { t: "drop"; thread: string; rev: number; id: number }
  | { t: "more"; thread: string; rev: number; id: number; text: string };
