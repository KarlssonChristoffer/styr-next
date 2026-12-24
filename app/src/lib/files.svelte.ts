import { untrack } from "svelte";
import { named, words, type Named } from "./named";
import { styr } from "./styr.svelte";
import { sshFolder } from "./words";

/** What the server says about a file. Mirrors `server/src/look.rs`. */
export interface Shown {
  kind: "text" | "picture" | "other" | "secret" | "gone";
  path: string;
  /** To show it in the computer's file manager. */
  folder: string | null;
  size: number;
  modified: number;
  /** Another one means that the file has changed. */
  stamp: string;
  text?: string;
  shortened?: boolean;
  damaged?: boolean;
  media?: string;
  data?: string;
  markdown?: boolean;
  /** A picture over `limit` bytes. */
  too_large?: boolean;
  limit?: number;
}

interface View extends Named {
  thread: string;
  /** When the agent named it. */
  since?: number;
  file: Shown | null;
  error: string;
  /** What has happened to the file since it was read. */
  now: "same" | "changed" | "gone" | "unknown";
  secret: boolean;
}

/** As many as the server takes at once. */
const MOST = 200;

class Files {
  view = $state<View | null>(null);
  /** Goes up when what was missing may be there: the agent has finished, or there is a new connection. */
  round = 0;
  /** The server is older than this. */
  #off = false;
  #asked = new Map<string, { names: Set<string>; found: Promise<Set<string>> }>();
  /** Every text on or near the screen, which is looked through again in a new round. */
  #near = new Set<() => void>();
  #reading = 0;
  /** The reading whose file is being asked about. */
  #looking = -1;

  /** Which of the names are files. Those from several replies go in one question. */
  exist(thread: string, names: string[]): Promise<Set<string>> {
    const open = this.#asked.get(thread);
    if (open) {
      for (const name of names) open.names.add(name);
      return open.found;
    }
    const all = new Set(names);
    const found = new Promise<void>((done) => setTimeout(done, 50)).then(async () => {
      this.#asked.delete(thread);
      const [list, there] = [[...all], new Set<string>()];
      for (let at = 0; at < list.length && !this.#off; at += MOST) {
        try {
          const said = await styr.call("POST", `/api/threads/${thread}/named`, { names: list.slice(at, at + MOST) });
          for (const name of said.found) there.add(name);
        } catch (e) {
          if (/ 404$/.test((e as Error).message)) this.#off = true;
          break;
        }
      }
      return there;
    });
    this.#asked.set(thread, { names: all, found });
    return found;
  }

  again() {
    this.#off = false;
    this.round++;
    for (const look of this.#near) look();
  }

  /** Calls `look` when the element comes near the screen, and once in every new round while it is there. */
  near(el: HTMLElement, look: () => void): () => void {
    let last = -1;
    const now = () => {
      if (last === this.round) return;
      last = this.round;
      look();
    };
    const watch = new IntersectionObserver(
      (seen) => {
        if (!seen.at(-1)!.isIntersecting) this.#near.delete(now);
        else {
          this.#near.add(now);
          now();
        }
      },
      { rootMargin: "200px" },
    );
    watch.observe(el);
    return () => {
      watch.disconnect();
      this.#near.delete(now);
    };
  }

  async open(thread: string, { name, line }: Named, since?: number) {
    this.view = { thread, name, line, since, file: null, error: "", now: "same", secret: false };
    await this.read();
  }

  /** Reads the open file, also again. `secret` is the user's yes to showing one that may hold secrets. */
  async read(secret = false) {
    const view = this.view;
    if (!view) return;
    view.secret ||= secret;
    const reading = ++this.#reading;
    const said = await this.#ask(view, view.secret ? "&secret=true" : "");
    // Closed, opened again or another one meanwhile.
    if (reading !== this.#reading) return;
    if (typeof said === "string") view.error = said;
    else {
      view.file = said;
      view.error = "";
      view.now = "same";
    }
  }

  /** Whether the open file is still the one on the screen. */
  async look() {
    const view = this.view;
    if (!view?.file || view.file.kind === "gone") return;
    const reading = this.#reading;
    // A slow disk may not have answered yet. More questions would only pile up.
    if (this.#looking === reading) return;
    this.#looking = reading;
    const said = await this.#ask(view, "&facts=true");
    if (this.#looking === reading) this.#looking = -1;
    if (reading !== this.#reading || !view.file) return;
    view.now = typeof said === "string" ? "unknown" : said.kind === "gone" ? "gone" : said.stamp === view.file.stamp ? "same" : "changed";
  }

  async #ask(view: View, how: string): Promise<Shown | string> {
    try {
      return await styr.call("GET", `/api/threads/${view.thread}/file?name=${encodeURIComponent(view.name)}${how}`);
    } catch (e) {
      const message = (e as Error).message;
      return / 404$/.test(message) ? "Update the Styr server to open files here." : message;
    }
  }

  close() {
    this.#reading++;
    this.view = null;
  }
}
export const files = new Files();

/** The item in the open thread that an element belongs to, by the row it is in. */
function saidAt(el: Element) {
  const key = Number(el.closest<HTMLElement>("[data-key]")?.dataset.key);
  return styr.talks[styr.current ?? ""]?.items.find((i) => i.id === key)?.ts;
}

function mark(el: HTMLElement, { name, line }: Named) {
  el.classList.add("named");
  el.setAttribute("role", "button");
  el.setAttribute("aria-haspopup", "dialog");
  el.tabIndex = 0;
  el.dataset.name = name;
  if (line) el.dataset.line = String(line);
}

/** What in a reply could be a file: links, words set as code and ordinary words. Not blocks of code, which are often examples. */
function candidates(box: HTMLElement): { el: HTMLElement | Text; names: ReturnType<typeof words> }[] {
  const all: ReturnType<typeof candidates> = [];
  const walk = document.createTreeWalker(box, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT, (node) => {
    if (node instanceof Text) return NodeFilter.FILTER_ACCEPT;
    const el = node as HTMLElement;
    if (el.matches("pre, .named, a[href]")) return NodeFilter.FILTER_REJECT;
    if (!el.matches("code, a[data-file]")) return NodeFilter.FILTER_SKIP;
    const one = named(el.dataset.file ?? el.textContent ?? "");
    if (one) all.push({ el, names: [{ ...one, from: 0, to: 0 }] });
    // A link to a file can still have the name of another one in it. One link is enough.
    return NodeFilter.FILTER_REJECT;
  });
  while (walk.nextNode()) {
    const text = walk.currentNode as Text;
    // A text beside the blocks belongs to Svelte, which must find it again.
    if (text.parentElement?.classList.contains("block")) continue;
    const names = words(text.data);
    if (names.length) all.push({ el: text, names });
  }
  return all;
}

/** Makes links of the names of files in a finished reply. `text` is only there so that a new text is looked through again. */
export const links = (_text: string) => (box: HTMLElement) => {
  const thread = styr.current;
  // Only in the thread. In a question that waits, Enter means something else.
  // The thread is replaced at every message about it, which is no reason to look again.
  if (!thread || !box.closest("[data-key]") || sshFolder(untrack(() => styr.threads[thread]?.cwd) ?? "")) return;
  let gone = false;
  const stop = files.near(box, async () => {
    const names = candidates(box).flatMap((c) => c.names.map((n) => n.name));
    if (!names.length) return;
    const found = await files.exist(thread, names);
    if (gone || !found.size) return;
    // Looked for again, since the text can have been drawn anew meanwhile.
    for (const { el, names } of candidates(box)) {
      if (!(el instanceof Text)) {
        if (found.has(names[0].name)) mark(el, names[0]);
        continue;
      }
      // From the end, so that the places before it stay right.
      for (const one of names.filter((n) => found.has(n.name)).reverse()) {
        const link = document.createElement("span");
        const name = el.splitText(one.from);
        name.splitText(one.to - one.from);
        name.replaceWith(link);
        link.append(name);
        mark(link, one);
      }
    }
  });
  const press = (e: MouseEvent | KeyboardEvent) => {
    const el = (e.target as Element).closest<HTMLElement>(".named");
    if (!el || (e instanceof KeyboardEvent && e.key !== "Enter" && e.key !== " ")) return;
    e.preventDefault();
    e.stopPropagation();
    if (e instanceof KeyboardEvent && e.repeat) return;
    // The end of marking the name to copy it is not a press.
    if (e instanceof MouseEvent && !getSelection()?.isCollapsed) return;
    el.focus({ preventScroll: true });
    void files.open(thread, { name: el.dataset.name!, line: Number(el.dataset.line) || undefined }, saidAt(el));
  };
  box.addEventListener("click", press);
  box.addEventListener("keydown", press);
  return () => {
    gone = true;
    stop();
    box.removeEventListener("click", press);
    box.removeEventListener("keydown", press);
  };
};
