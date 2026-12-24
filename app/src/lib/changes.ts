import type { Json } from "./types";

/** One file that differs. Mirrors `server/src/changes.rs`. */
export interface ChangedFile {
  path: string;
  old?: string;
  kind: "new" | "changed" | "deleted" | "renamed" | "untracked" | "conflict" | "project" | "undone";
  plus: number;
  minus: number;
  binary?: boolean;
  large?: boolean;
  filtered?: boolean;
  mixed?: boolean;
  runs?: boolean;
  patch?: string;
  cut?: boolean;
}
export interface Changes {
  /** What it is compared with: where the thread's branch began, the folder when the agent started, or only the last commit. */
  since: "branch" | "start" | "commit";
  at?: number;
  commit?: string;
  total: number;
  plus: number;
  minus: number;
  /** Files with changes from before, not touched since. */
  before: number;
  /** Files with changes from before that have changed again. Their lines are not in the sum. */
  mixed?: number;
  files: ChangedFile[];
  /** Files whose changes from before are no longer where they were. */
  lost?: number;
  /** The commits since then are not only new ones on top of the one it began with. */
  moved?: boolean;
  part?: boolean;
  more_new?: boolean;
}

const some = (n: number, one: string, many = one + "s") => `${n} ${n === 1 ? one : many}`;

export function headline(all: Changes): string {
  const what = all.since === "commit" ? "uncommitted file" : "changed file";
  if (!all.total) return `No ${what}s`;
  return (all.more_new ? "At least " : "") + some(all.total, what) + (all.mixed ? `, ${all.mixed} also changed before` : "") + (all.moved || all.lost ? ", may include earlier work" : "");
}

/** What is compared, then everything that is left out or uncertain. */
export function compared(all: Changes): string[] {
  const at = new Date(all.at ?? 0).toLocaleString("en-GB", { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  const last = all.commit ? `the last commit (${all.commit})` : "an empty project, since nothing is committed";
  const first = {
    branch: `Compared with the commit where this thread's branch began (${all.commit}). Everything since then is included, committed or not.`,
    start: `Compared with how this folder looked when the agent started, ${at}. Changes made by you or others since then are included, also what was brought in.`,
    commit: `Styr does not know how this folder looked when the agent started. This is compared with ${last}, and some of it may be from before.`,
  }[all.since];
  return [
    first,
    all.before && `${some(all.before, "file")} with changes from before the agent started, and the same now, ${all.before === 1 ? "is" : "are"} left out.`,
    all.mixed && "Files that had changes before and have changed again are not in the sum of lines.",
    all.moved && "Commits from before, or merged or moved here from elsewhere, are included. Styr cannot tell them from the agent's.",
    all.lost && "Earlier changes are gone from their place. If they were moved into another file, they count as new there.",
    all.part && "Only this thread's folder is shown. It is a part of a larger project.",
    all.more_new && "There are more new files than Styr reads. Only some of them are included.",
    all.total > all.files.length && `Only the first ${all.files.length} of ${all.total} files are listed.`,
  ].filter((line) => typeof line === "string");
}

const picture = (path: string) => /\.(png|jpe?g|gif|webp|bmp|ico|avif|tiff?|heic)$/i.test(path);

export function kind(f: ChangedFile): string {
  const what = f.binary && !f.large ? (picture(f.path) ? " picture" : " binary file") : "";
  if (f.kind === "untracked") return `New${what}, not in Git yet`;
  const said: Record<string, string> = { new: "New", changed: "Changed", deleted: "Deleted", renamed: "Renamed", conflict: "Conflict", project: "Another Git project", undone: "Earlier change is gone" };
  return (said[f.kind] ?? "Changed") + what;
}

/** What the lines do not say, or why there are none. */
export function remarks(f: ChangedFile): string[] {
  const runs = f.runs === undefined ? "" : f.runs ? "It can now be run as a program." : "It can no longer be run as a program.";
  const mixed = f.mixed ? "It had changes before the agent started. They are included here." : "";
  let none = "";
  if (f.kind === "undone") none = "It had uncommitted changes when the agent started. They are no longer there.";
  else if (f.kind === "project") none = "This folder is a Git project of its own. Styr does not look inside it.";
  else if (f.filtered) none = "It goes through a Git filter, such as Git LFS. Styr does not run filters, so it cannot tell what changed inside.";
  else if (f.large) none = "It is larger than 2 MB, so Styr does not compare it.";
  else if (f.binary) none = "It is not text, so there are no lines to show.";
  else if (f.cut) none = f.patch ? "Only the beginning is shown. Open the file to see the rest." : "Left out, since all the changes are too much to show at once. Open the file to see it.";
  else if (!f.patch && !runs) none = f.kind === "renamed" ? "Only the name changed." : f.plus + f.minus ? "It changed while Styr was reading. Refresh to see it." : f.kind === "changed" ? "There are no lines to show." : "The file is empty.";
  return [mixed, runs, none].filter(Boolean);
}

/** Why there is nothing to show. */
export function why(no: string): string {
  const said: Record<string, string> = {
    ssh: "Styr cannot show changes in an SSH folder yet. Ask the agent what it changed.",
    no_git: "Changes are not shown, since this folder is not a Git project.",
    untrusted: "Changes are not shown, since this folder is not approved. Approve it in New thread.",
    other: "Changes are not shown, since another project is in this folder now.",
    large: "Changes are not shown, since the project has too many files.",
    gone: "Changes are not shown, since the folder is gone.",
    slow: "Reading the changes took too long.",
  };
  return said[no] ?? "Styr could not read the changes.";
}

/** From the server, or null while there is nothing to tell. */
export type Answer = { all: Changes } | { no: string } | null;
export function answer(said: Json): Answer {
  if (said?.no === "waiting") return null;
  return typeof said?.no === "string" ? { no: said.no } : Array.isArray(said?.files) ? { all: said } : { no: "failed" };
}
