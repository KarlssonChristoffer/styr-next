import type { Item } from "./types";

/** The files as they were just before a message, or just before they were put back. */
export interface Point {
  id: string;
  uuid: string | null;
  at: number;
  /** Why nothing was saved. */
  missing: string | null;
  /** Saved because files were about to be put back `to` another point. */
  back: boolean;
  to: string | null;
  /** False on a `back` that was cut off halfway. */
  done: boolean;
  /** The note in the thread that tells about it. */
  note: number | null;
}
export interface Undoing {
  offered: boolean;
  why: string | null;
  points: Point[];
}
/** What going back would do. Mirrors `Look` in `server/src/snapshot.rs`. */
export interface Look {
  files: { what: "change" | "restore" | "remove"; path: string }[];
  kept: { path: string; why: string }[];
  commits: number;
  moved: boolean;
  seen: string;
}
interface Looking {
  thread: string;
  point: string;
  /** The message it goes back to before. Null for undoing an undo. */
  words: string | null;
  look: Look | null;
  error: string | null;
  busy: boolean;
}

export type Mark = { point: string; why?: undefined } | { why: string; point?: undefined };
type Call = (method: string, path: string, body?: unknown) => Promise<any>;

export const summary = (files: number) => (files === 1 ? "1 file" : `${files} files`);

/** Undo from a message. The server keeps the files; this is what the window knows about it. */
export class Undo {
  threads = $state<Record<string, Undoing>>({});
  looking = $state<Looking | null>(null);
  #on = false;
  /** Goes up at each reconnect. An answer from before it is not taken in. */
  #line = 0;
  /** What was told last about each thread. An answer asked for before that is older. */
  #told = new Map<string, Undoing>();
  #call: Call;

  constructor(call: Call) {
    this.#call = call;
  }

  /** The line is new. Older servers have no undo. */
  start(on: boolean) {
    this.#on = on;
    this.#line++;
    this.#told.clear();
    this.threads = {};
  }

  hear(thread: string, undoing: Undoing) {
    this.#told.set(thread, undoing);
    this.threads[thread] = undoing;
  }

  async load(thread: string) {
    if (!this.#on) return;
    const [line, told] = [this.#line, this.#told.get(thread)];
    const undoing = await this.#call("GET", `/api/threads/${thread}/undo`).catch(() => null);
    if (undoing && line === this.#line && told === this.#told.get(thread)) this.threads[thread] = undoing;
  }

  why(thread: string): string | null {
    const undoing = this.threads[thread];
    return undoing && !undoing.offered ? undoing.why : null;
  }

  /** The undo point of each message the agent has read, or why it has none. */
  marks(thread: string, items: readonly Item[]): Map<number, Mark> {
    const marks = new Map<number, Mark>();
    const undoing = this.threads[thread];
    if (!undoing?.offered) return marks;
    // A message sent again has more than one. The newest counts.
    const points = new Map(undoing.points.map((p) => [p.uuid, p]));
    let begun = false;
    for (const item of items) {
      if (item.kind !== "user") continue;
      const point = points.get(item.uuid);
      begun ||= !!point;
      // Older than all that are kept. There is no need to say so at each of them.
      if (!begun || item.status !== "read") continue;
      if (!point) marks.set(item.id, { why: "Styr has no saved files from before this message." });
      else marks.set(item.id, point.missing ? { why: point.missing } : { point: point.id });
    }
    return marks;
  }

  /** What a note about files put back can be undone with. */
  after(thread: string, note: number): string | undefined {
    return this.threads[thread]?.points.find((p) => p.back && p.note === note)?.id;
  }

  /** Files being put back, cut off halfway and not settled since. */
  cut(thread: string): Point | undefined {
    return this.threads[thread]?.points.findLast((p) => p.back && !p.done);
  }

  /** Shows what going back would change. Nothing is changed until `yes`. */
  async look(thread: string, point: string, words: string | null) {
    this.looking = { thread, point, words, look: null, error: null, busy: false };
    // The one in the state, to tell it from any that replaces it.
    const mine = this.looking;
    try {
      const look: Look = await this.#call("GET", `/api/threads/${thread}/undo/${point}`);
      if (this.looking !== mine) return;
      mine.look = look;
      // With nothing left to do, the server has settled one that was cut off.
      if (!look.files.length) await this.load(thread);
    } catch (e) {
      if (this.looking === mine) mine.error = (e as Error).message;
    }
  }

  again() {
    const now = this.looking;
    if (now) return this.look(now.thread, now.point, now.words);
  }

  /** Does what was shown, and only if the files are still the same. */
  async yes(): Promise<boolean> {
    const mine = this.looking;
    if (!mine?.look || mine.busy) return false;
    mine.busy = true;
    try {
      await this.#call("POST", `/api/threads/${mine.thread}/undo/${mine.point}`, { seen: mine.look.seen });
      if (this.looking === mine) this.looking = null;
      return true;
    } catch (e) {
      mine.error = (e as Error).message;
      mine.look = null;
      mine.busy = false;
      return false;
    }
  }

  close() {
    this.looking = null;
  }
}
