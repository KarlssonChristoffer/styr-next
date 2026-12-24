import { adopt, prepend, valid, validAnswer, type Content, type Saved } from "./drafts.svelte";
import { takeOver } from "./outbox";
import { borrowPictures, unpack } from "./pictureStore";
import type { Outgoing, Picture } from "./styr.svelte";

// What the user wrote and an earlier window saved where this one does not look:
// - `draft:<thread>`, `creating` and `outgoing:<message>` from 0.2.0 and the first 0.3.0, which knew nothing of servers.
// - Records under another key than the server has now, since its key file was lost.
// A thread's ID is made by one server and never used again, so a record for a thread the server has is its own. Anything else
// is only shown, and the user chooses. An old record goes away once the new one is saved, never before.

/** One old record the user has to decide about. The text is all that is in it. */
export type Found = Content & { key: string; raw: string; missing: boolean; sent: boolean };
/** By the message box they show at: a thread's, or "new" for those nobody can place. */
export const found = $state<Record<string, Found[]>>({});

const SCOPED = /^(thread-draft|server-outgoing):([0-9a-f]{64}):(.+)$/;
const still = ({ key, raw }: Pick<Found, "key" | "raw">) => () => localStorage.getItem(key) === raw;
const letGo = ({ key }: Pick<Found, "key">) => () => localStorage.removeItem(key);

type Old = { key: string; raw: string; scope: string } & (
  | { kind: "draft"; id: string; draft: Saved; revision?: string }
  | { kind: "sent"; id: string; message: Outgoing; at: unknown });

const whole = (images: unknown): images is Picture[] => Array.isArray(images) && images.every(p => typeof p?.media === "string" && typeof p.data === "string");

/** A record as it was saved, or null when it is not one. Pictures that are gone are left out and told about. */
function parse(key: string, raw: string): (Old & { missing: boolean }) | null {
  const plain = (id: string): Old & { missing: boolean } => ({ key, raw, scope: "", missing: false, kind: "draft", id, draft: { text: raw, images: [], pending: [] } });
  if (key === "creating") return { ...plain("new"), kind: "draft", draft: { text: "", images: [], pending: [], creating: { text: raw, images: [] } } };
  if (key.startsWith("draft:")) return plain(key.slice(6));
  const scoped = SCOPED.exec(key);
  if (!scoped && !key.startsWith("outgoing:")) return null;
  const [type, scope, rest] = scoped ? scoped.slice(1) : ["server-outgoing", "", key.slice(9)];
  if (rest.startsWith("picture-pin:")) return null;
  const data = unpack(raw, true);
  let missing = false;
  const present = <T extends Content>(content: T): T => {
    if (!Array.isArray(content?.images)) return content;
    const images = content.images.filter(p => whole([p]));
    missing ||= images.length < content.images.length;
    return { ...content, images };
  };
  if (type === "server-outgoing") {
    const message = present(data.message);
    if (typeof data.thread !== "string" || !valid(message) || typeof message.uuid !== "string" || rest !== (message.slot ?? message.uuid)) return null;
    return { key, raw, scope, missing, kind: "sent", id: data.thread, message, at: data.at };
  }
  const draft: Saved = { ...present(data), pending: Array.isArray(data.pending) ? data.pending.map(present) : [] };
  if (draft.creating) draft.creating = present(draft.creating);
  if (!valid(draft) || !draft.pending.every(p => valid(p) && typeof p.uuid === "string") || (draft.creating && !valid(draft.creating))) return null;
  if (!Array.isArray(draft.answers) || !draft.answers.every(validAnswer)) delete draft.answers;
  return { key, raw, scope, missing, kind: "draft", id: rest, draft, revision: draft.revision };
}

/** Everything in a record, for one that cannot be placed. */
function contents(old: Old): Content {
  if (old.kind === "sent") return { text: old.message.text, images: old.message.images };
  const { creating, pending, answers = [] } = old.draft;
  const words = answers.flatMap(b => b.own.map(q => ({ text: b.given[q], images: [] })));
  return [creating, ...pending, ...words, old.draft].filter(c => !!c).reduceRight<Content>((after, c) => prepend(c, after), { text: "", images: [] });
}

function show(name: string, old: Old & { missing: boolean }, content = contents(old)) {
  const { key, raw, missing } = old;
  const sent = old.kind === "sent" || !!old.draft.creating;
  // Not `??=` and `push`, which would leave out what Svelte follows.
  if (content.text || content.images.length || missing) found[name] = [...(found[name] ?? []), { ...content, key, raw, missing, sent }];
}

/**
 * Brings back everything that is this server's and shows the rest. Gives the unconfirmed messages by thread, for the outbox,
 * and whether a first message came back that may have been sent.
 * `newKey` says that the server lost its key once. Otherwise a record under another key is another server's, and is left alone.
 */
export async function recover(scope: string, has: (thread: string) => boolean, newKey: boolean) {
  const box: Record<string, Outgoing[]> = {};
  let first = false;
  const raws = new Map<string, string>();
  try {
    for (const key of Object.keys(localStorage)) {
      const other = SCOPED.exec(key)?.[2];
      if (other === scope || !(other || key === "creating" || key.startsWith("draft:") || key.startsWith("outgoing:"))) continue;
      const raw = localStorage.getItem(key);
      if (raw) raws.set(key, raw);
    }
  } catch {
    return { box, first };
  }
  const scopes = new Map<string, [string, string][]>();
  for (const [key, raw] of raws) {
    const other = SCOPED.exec(key)?.[2] ?? "";
    scopes.set(other, [...(scopes.get(other) ?? []), [key, raw]]);
  }
  for (const [other, records] of scopes) {
    // Also when it knows the same threads. A copy of the database with a key of its own does, and the original is still in use.
    if (other && !newKey) continue;
    if (other) await borrowPictures(other, records.map(([, raw]) => raw));
    const olds = records.flatMap(([key, raw]) => {
      try {
        return parse(key, raw) ?? [];
      } catch {
        // A damaged record stays where it is and must not hide the others.
        return [];
      }
    }).filter(old => !Object.hasOwn(Object.prototype, old.id));
    // A lost key that saved something for one of these threads was this server's, and so is all under it.
    const ours = !!other && olds.some(old => has(old.id));
    // The window can close after a message was put in line and before its draft was cleared.
    const sent = new Map(olds.flatMap(old => old.kind === "sent" ? [[old.message.uuid, old.message] as const] : []));
    for (const old of olds) {
      const mine = has(old.id) || (ours && old.id === "new");
      if (!mine || old.missing) {
        show(has(old.id) ? old.id : "new", old);
        continue;
      }
      if (old.kind === "sent") {
        const message = await takeOver(old.id, old.message, old.at, still(old), letGo(old));
        if (message === null) show(old.id, old);
        else if (message !== "gone") (box[old.id] ??= []).push(message);
        continue;
      }
      const { draft } = old;
      const again = old.revision && sent.get(old.revision);
      const own = draft.creating ? prepend(draft.creating, draft) : again && again.text === draft.text.trim() ? { text: "", images: [] } : draft;
      const result = await adopt(old.id, { ...draft, ...own }, false, still(old), letGo(old));
      // What waits for the server's word comes in with the draft, whichever way the user chooses.
      if (result === "done") first ||= !!draft.creating;
      else if (still(old)()) show(old.id, old, own);
    }
  }
  return { box, first };
}

/** The user has chosen: with `use` the text goes into the message box, otherwise it is deleted. False when nothing could be saved. */
export async function decide(name: string, item: Found, use: boolean): Promise<boolean> {
  let rest: Pick<Saved, "pending" | "answers"> = { pending: [] };
  try {
    const old = parse(item.key, item.raw);
    // In a thread of its own these are not in the text shown, and must not go with it.
    if (old?.kind === "draft" && old.id === name && !old.missing && name !== "new") rest = { pending: old.draft.pending, answers: old.draft.answers };
  } catch {
    // Only the text shown is left of it.
  }
  const content = use ? { text: item.text, images: $state.snapshot(item.images) } : { text: "", images: [] };
  if (await adopt(name, { ...content, ...rest }, true, still(item), letGo(item)) !== "done") return false;
  found[name] = found[name].filter(f => f.key !== item.key);
  return true;
}
