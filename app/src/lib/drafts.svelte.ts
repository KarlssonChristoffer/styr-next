import { SvelteMap } from "svelte/reactivity";
import { arrived } from "./request";
import { expandCopy } from "./pictureCopy";
import { checkpoint, MissingPicture, openPictures, pack, preparePictures, protect, stagePicture, unpack } from "./pictureStore";
import type { Picture } from "./styr.svelte";
import type { Item } from "./types";

export type Content = { text: string; images: Picture[] };
export type Withdrawal = Content & { uuid: string };
/** The last first message that was sent without a confirmation. The digest tells whether a new try is the same request. */
export type Attempt = { uuid: string; digest: string };
/**
 * Answers to one request that are not confirmed yet. `own` names the questions answered in the user's own words, `sent` the
 * one whose answer completed the set, `attempt` that very set, and `back` a question whose words went back to the draft after a failed send.
 */
export type Begun = { request: string; given: Record<string, string>; own: string[]; sent?: string; attempt?: string; back?: [question: string, words: string] };
export type Saved = Content & { revision?: string; pending: Withdrawal[]; creating?: Content; attempt?: Attempt; answers?: Begun[] };

export const pictures: Record<string, Picture[]> = Object.create(null);
export const drafts = $state<Record<string, string>>({});
export let recoveredFirst = false;

let prefix = "";
let creating: Content | undefined;
let attempt: Attempt | undefined;
const unsaved = new Set<string>();
// Only the checkpoint restored into the editable box can be retired by a save.
const resumed = new Map<string, string>();
// A successful write can still lose a race with a different browser process.
const edited = new Set<string>();
const stored = new Map<string, { raw: string; revision: string }>();
const pending = new Map<string, Withdrawal[]>();
const begun = new SvelteMap<string, Begun[]>();
/** The answers in the shared record when this window last read or wrote it. */
const shared = new Map<string, string>();
// Drafts another window has changed, where this one still follows the answers. `stored` then says nothing about those.
const beside = new Set<string>();
/** Goes up when another window has changed the answers. A choice made before the user could see that does not count. */
const answersChanged = $state<Record<string, number>>({});
export const changesTo = (id: string) => answersChanged[id] ?? 0;
// Words moved from an answer to the draft in this window only. The shared record still has them as an answer.
const moved = new Set<string>();
const receivers = new Map<string, (text: string, images: Picture[]) => void>();

export function valid(content: Content) {
  return typeof content?.text === "string" && Array.isArray(content.images) &&
    content.images.every(p => typeof p?.media === "string" && typeof p.data === "string");
}

export function validAnswer(b: Begun) {
  return typeof b?.request === "string" && !!b.given && Object.values(b.given).every(v => typeof v === "string") &&
    Array.isArray(b.own) && b.own.every(q => typeof b.given[q] === "string") &&
    (b.attempt === undefined || typeof b.attempt === "string") && (b.sent === undefined || typeof b.given[b.sent] === "string") &&
    (b.back === undefined || (Array.isArray(b.back) && b.back.length === 2 && b.back.every(v => typeof v === "string")));
}

function current(id: string): Content {
  return { text: drafts[id] ?? "", images: pictures[id] ?? [] };
}

function update(id: string, { text, images }: Content) {
  if (text) drafts[id] = text;
  else delete drafts[id];
  pictures[id] = images;
}

// A conflict copy stays in this tab, outside the sendable draft and the outbox.
export const unavailable = $state<Record<string, string>>({});
/** `unprotected`: another tab may remove the pictures once this one is closed. */
type Recovery = Content & { missing?: boolean; unprotected?: boolean };
export const localCopies = $state<Record<string, Recovery>>({});
export const interrupted = $state<Record<string, Recovery>>({});
const copyKey = (id: string) => prefix + "copy:" + id;

export function dismissCopy(id: string, fromEdit = false) {
  try {
    sessionStorage.removeItem(fromEdit ? prefix + id : copyKey(id));
    delete (fromEdit ? interrupted : localCopies)[id];
  } catch {
    // Leave the copy visible if the browser refuses to remove it.
  }
}

/** Try again to protect the pictures in visible copies. Without `all`, only those that still carry the warning. */
export function protectCopies(all = false) {
  for (const [copies, keyOf] of [[localCopies, copyKey], [interrupted, (id: string) => prefix + id]] as const) {
    for (const [id, copy] of Object.entries(copies)) {
      if (!all && !copy.unprotected) continue;
      try {
        if (protect(sessionStorage.getItem(keyOf(id)) ?? "")) delete copy.unprotected;
        else copy.unprotected = true;
      } catch {
        copy.unprotected = true;
      }
    }
  }
}

/** An edit that has not reached the shared draft, for example because storage is full. */
export const isUnsaved = (id: string) => unsaved.has(id);

export function sameDraft(a: Content, b: Content) {
  return a.text === b.text && a.images.length === b.images.length &&
    a.images.every((p, i) => p.data === b.images[i].data && p.media === b.images[i].media);
}

export function preserveConflict(id: string, leaving = false) {
  const first = leaving && id === "new" && creating;
  const draft = first ? prepend(first, current(id)) : current(id);
  const base = stored.get(id);
  // A conflict known before the first keystroke gives time to pack.
  preparePictures(draft.images);
  // A stale but unedited display may already have been sent in another window.
  if (!draft.text && !draft.images.length) return true;
  try {
    if (!first && base && sameDraft(draft, unpack(base.raw))) {
      const shared = localStorage.getItem(prefix + id);
      if (!edited.has(id) || !shared) return true;
      const { text, images } = JSON.parse(shared);
      if (pack(draft) === pack({ text, images })) return true;
    }
    if (localCopies[id]) return false;
    try {
      if (checkpoint(copyKey(id), draft) === false) return false;
    } catch (error) {
      // Keep the text separate from an earlier incomplete edit. Never offer
      // this as a complete draft when the pictures could not be saved.
      if (leaving && draft.images.length) checkpoint(copyKey(id), { text: draft.text, incomplete: true });
      throw error;
    }
    return true;
  } catch {
    return false;
  }
}

export function prepend(message: Content, draft: Content): Content {
  return { text: [message.text, draft.text].filter(Boolean).join("\n"), images: [...message.images, ...draft.images] };
}

// Only a warning, never a sendable draft. The empty string means even the
// text did not fit. Keep content out of history, including when storage is full.
export const incomplete = $state<Record<string, string>>({});

// pagehide is too late to write history. A revision marker survives a full
// session store without exposing message contents or changing shared storage.
function markEdit(id: string, field: "styrImages" | "styrCleared", pending = true) {
  if (typeof history === "undefined") return;
  const key = prefix + id;
  try {
    const { [field]: previous = {}, ...rest } = history.state ?? {};
    const revision = stored.get(id)?.revision ?? null;
    if (pending ? previous[key] === revision : !Object.hasOwn(previous, key)) return;
    const marks = { ...previous };
    if (pending) marks[key] = revision;
    else delete marks[key];
    history.replaceState(Object.keys(marks).length ? { ...rest, [field]: marks } : rest, "");
  } catch {
    // The usual session checkpoint still runs when history is unavailable.
  }
}

export function dismissIncomplete(id: string) {
  delete incomplete[id];
  markEdit(id, "styrImages", false);
  try {
    const key = prefix + id;
    const raw = sessionStorage.getItem(key);
    if (raw && JSON.parse(raw).incomplete) sessionStorage.removeItem(key);
  } catch {
    // The session store may be unavailable.
  }
}

// A reload can cancel a queued Web Lock. Keep the last edit in this tab only,
// without touching the shared record or granting ourselves the lock.
export function checkpointDrafts() {
  const candidates = new Set([...unsaved, ...edited]);
  if (creating) candidates.add("new");
  for (const id of candidates) {
    try {
      const key = prefix + id;
      if (draftChanged(id)) {
        preserveConflict(id, true);
        continue;
      }
      const base = stored.get(id);
      if (!unsaved.has(id)) continue;
      const draft = id === "new" && creating ? prepend(creating, current(id)) : current(id);
      // Keep references to unchanged images, never a copy of the previous draft.
      const prior: Saved | undefined = base && unpack(base.raw);
      const saved = prior?.images ?? [];
      const images = draft.images.map(image => {
        const index = saved.findIndex(p => p.media === image.media && p.data === image.data);
        return index < 0 ? image : index;
      });
      // Remounting the saved draft must not replace a still-visible recovery notice.
      if (Object.hasOwn(incomplete, id) && draft.text === (prior?.text ?? "") &&
        images.length === saved.length && images.every((image, i) => image === i)) continue;
      if (interrupted[id] || incomplete[id] !== undefined) {
        if (edited.has(id)) preserveConflict(id, true);
        continue;
      }
      const revision = base?.revision ?? null;
      try {
        checkpoint(key, { revision, text: draft.text, images, ...(moved.has(id) ? { answers: begun.get(id) ?? [] } : {}) });
      } catch {
        if (images.length) checkpoint(key, { revision, text: draft.text, incomplete: true });
      }
    } catch {
      // Storage can be full or unavailable. Never evict another draft.
    }
  }
  // Room may have returned, or a pin been removed, since these were shown.
  protectCopies(true);
}

function takeClears() {
  const edits = new Map<string, Content>();
  if (typeof history === "undefined" || !history.state?.styrCleared) return edits;
  const { styrCleared, ...rest } = history.state;
  const remaining = { ...styrCleared };
  for (const [key, revision] of Object.entries(styrCleared)) {
    if (!key.startsWith(prefix)) continue;
    delete remaining[key];
    const id = key.slice(prefix.length);
    const base = stored.get(id);
    if (base && revision === base.revision) edits.set(id, { text: "", images: [] });
  }
  try {
    history.replaceState(Object.keys(remaining).length ? { ...rest, styrCleared: remaining } : rest, "");
  } catch {
    // A committed write changes the revision, making the marker obsolete.
  }
  return edits;
}

async function resumeEdits() {
  const edits = takeClears();
  // pagehide is too late to update history. A matching marker without a
  // completed checkpoint means the tab could not save the image edit.
  if (typeof history !== "undefined") {
    for (const [key, revision] of Object.entries(history.state?.styrImages ?? {})) {
      if (!key.startsWith(prefix)) continue;
      const id = key.slice(prefix.length);
      if (!id || Object.hasOwn(Object.prototype, id)) continue;
      if (revision === (stored.get(id)?.revision ?? null)) incomplete[id] = "";
      else markEdit(id, "styrImages", false);
    }
  }
  let keys: string[] = [];
  try {
    keys = Object.keys(sessionStorage);
  } catch {
    // A disabled session store must not block opening shared drafts.
  }
  for (const key of keys) {
    if (!key.startsWith(prefix)) continue;
    const suffix = key.slice(prefix.length);
    const copy = suffix.startsWith("copy:");
    const id = copy ? suffix.slice(5) : suffix;
    if (!id || Object.hasOwn(Object.prototype, id)) continue;
    try {
      const raw = sessionStorage.getItem(key);
      if (!raw) continue;
      const { revision, text, images, incomplete: partial, answers } = unpack(raw, true);
      if (typeof text !== "string") continue;
      if (partial) {
        if (copy) localCopies[id] = { text, missing: true, images: [] };
        else incomplete[id] = text;
        continue;
      }
      if (!Array.isArray(images)) continue;
      await expandCopy(images);
      // An edit about to be saved needs a shared copy that fits the draft.
      if (!copy) for (const image of images) if (typeof image?.data === "string") await stagePicture(image.data);
      const base = stored.get(id);
      // An index can only address a picture in the exact revision it came from.
      const stale = !copy && (revision !== (base?.revision ?? null) || draftChanged(id));
      const saved: Picture[] = !copy && !stale && base ? unpack(base.raw).images : [];
      const resolved = images.map(p => typeof p === "number" ? saved[p] : p);
      const available = resolved.filter(p => typeof p?.media === "string" && typeof p.data === "string");
      const draft = { text, images: available };
      const missing = available.length !== images.length;
      if (copy || stale || missing) {
        if (!copy && !text && !images.length) {
          sessionStorage.removeItem(key);
          continue;
        }
        const copies = copy ? localCopies : interrupted;
        copies[id] = missing ? { ...draft, missing } : draft;
        if (!copy) edits.delete(id);
        continue;
      }
      // A later edit supersedes an earlier clear. Keep the checkpoint until
      // the locked write succeeds, even when another document wins the lock.
      delete incomplete[id];
      markEdit(id, "styrImages", false);
      edits.delete(id);
      resumed.set(id, raw);
      if (Array.isArray(answers) && answers.every(validAnswer)) {
        begun.set(id, answers);
        moved.add(id);
      }
      void keep(id, text, available);
    } catch {
      // Ignore damaged data without discarding the original record.
    }
  }
  for (const [id, draft] of edits) {
    if (localStorage.getItem(prefix + id) === (stored.get(id)?.raw ?? null)) void keep(id, draft.text, draft.images);
  }
  // A warning shown before the reload must still be there after it.
  protectCopies(true);
}

// Use a stable identifier across port changes. Unscoped legacy keys have no proven owner here. See earlier.svelte.ts.
export async function openDrafts(token: string) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token));
  const scope = Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
  await openPictures(scope);
  prefix = "thread-draft:" + scope + ":";
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix)) continue;
    const id = key.slice(prefix.length);
    if (!id || id.startsWith("picture-pin:") || Object.hasOwn(Object.prototype, id)) continue;
    let raw;
    try {
      raw = localStorage.getItem(key);
      if (!raw) continue;
      const data: Saved = unpack(raw);
      if (!valid(data) || !Array.isArray(data.pending) || !data.pending.every(p => valid(p) && typeof p.uuid === "string")) continue;
      if (data.creating && (id !== "new" || !valid(data.creating))) continue;
      // Older records lack a revision. Identify them without rewriting another window's draft.
      const revision = typeof data.revision === "string" ? data.revision :
        Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(raw)))).join(".");
      stored.set(id, { raw, revision });
      if (data.creating) recoveredFirst = true;
      if (id === "new" && typeof data.attempt?.uuid === "string" && typeof data.attempt.digest === "string") attempt = data.attempt;
      update(id, data.creating ? prepend(data.creating, data) : data);
      if (data.pending.length) pending.set(id, data.pending);
      if (Array.isArray(data.answers) && data.answers.every(validAnswer)) {
        begun.set(id, data.answers);
        shared.set(id, JSON.stringify(data.answers));
      }
    } catch (error) {
      if (error instanceof MissingPicture && raw) {
        const data = JSON.parse(raw);
        unavailable[id] = [data.creating?.text, data.text].filter(t => typeof t === "string").join("\n");
      }
      // A damaged record must not prevent other threads opening or be silently overwritten.
    }
  }
  await resumeEdits();
  return scope;
}

// A storage event can arrive after Enter. Check the same snapshot at send time as at save time.
export function draftChanged(id: string) {
  if (!prefix) return false;
  try {
    const raw = localStorage.getItem(prefix + id);
    return (raw !== (stored.get(id)?.raw ?? null) || beside.has(id)) && !takeAnswers(id, raw);
  } catch {
    return true;
  }
}

/**
 * Another window that answers a question changes the record but not the draft. Takes in the answers, so that every window
 * shows the same ones and can go on. False when anything else in the record is different.
 */
function takeAnswers(id: string, raw: string | null) {
  const rest = (raw?: string | null) => {
    const { text = "", images = [], pending = [], creating, attempt }: Partial<Saved> = raw ? JSON.parse(raw) : {};
    return JSON.stringify([text, images, pending, creating, attempt]);
  };
  if (moved.has(id)) return raw === (stored.get(id)?.raw ?? null);
  const { revision, answers = [] }: Partial<Saved> = raw ? JSON.parse(raw) : {};
  if (!Array.isArray(answers) || !answers.every(validAnswer)) return false;
  const news = JSON.stringify(answers);
  if (news !== (shared.get(id) ?? "[]")) {
    if (answers.length) begun.set(id, answers);
    else begun.delete(id);
    shared.set(id, news);
    answersChanged[id] = changesTo(id) + 1;
  }
  beside.add(id);
  if (rest(raw) !== rest(stored.get(id)?.raw)) return false;
  if (raw === null) stored.delete(id);
  else if (typeof revision === "string") stored.set(id, { raw, revision });
  else return false;
  beside.delete(id);
  return true;
}

// Serialize competing windows and compare the entire last observed record under the lock.
// Never let an old composer overwrite a newer draft, a pending withdrawal or its recovery.
async function write(id: string, change: (waiting: Withdrawal[]) => boolean, publishing = false) {
  if (!prefix) return false;
  const key = prefix + id;
  const commit = () => {
    try {
      if (draftChanged(id)) return false;
      const saved = change(pending.get(id) ?? []);
      // Firefox may publish localStorage to other processes only at the end of this task.
      // Keep the lock across that boundary when handing off a draft for delivery.
      if (saved && publishing) return new Promise<boolean>(resolve => setTimeout(() => resolve(true), 0));
      return saved;
    } catch {
      // Firefox also reports exceptions escaping a lock callback as window errors.
      return false;
    }
  };
  try {
    return await navigator.locks.request(key, commit);
  } catch {
    return false;
  }
}

// Draft, images, interrupted creation, pending UUIDs and unconfirmed answers change in one storage operation.
function save(id: string, content: Content, waiting: Withdrawal[], answers = begun.get(id) ?? []) {
  const first = id === "new" ? creating : undefined;
  if (content.text || content.images.length || waiting.length || first || answers.length) {
    const previous = stored.get(id);
    const data = { ...content, pending: waiting, creating: first, attempt: id === "new" ? attempt : undefined, answers: answers.length ? answers : undefined };
    if (!previous || pack({ ...data, revision: previous.revision }) !== previous.raw) {
      const revision = crypto.randomUUID();
      const raw = pack({ ...data, revision });
      localStorage.setItem(prefix + id, raw);
      stored.set(id, { raw, revision });
    }
  } else {
    localStorage.removeItem(prefix + id);
    stored.delete(id);
    edited.delete(id);
  }
  unsaved.delete(id);
  moved.delete(id);
  const checkpoint = resumed.get(id);
  if (checkpoint !== undefined) {
    const key = prefix + id;
    try {
      if (sessionStorage.getItem(key) === checkpoint) sessionStorage.removeItem(key);
      resumed.delete(id);
    } catch {
      // Keep the comparison for another save if session storage is blocked.
    }
  }
  if (!Object.hasOwn(incomplete, id)) markEdit(id, "styrImages", false);
  if (waiting.length) pending.set(id, waiting);
  else pending.delete(id);
  if (answers.length) begun.set(id, answers);
  else begun.delete(id);
  shared.set(id, JSON.stringify(answers));
  return true;
}

// A revision is already a random UUID persisted before dispatch. Two processes may still
// see that same snapshot after a lock handoff. Never lend its ID to an unsaved edit.
function savedId(id: string, draft: Content) {
  const entry = stored.get(id);
  if (!entry || !/^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i.test(entry.revision)) return;
  const base: Saved = unpack(entry.raw);
  if (!base.creating && sameDraft({ ...base, text: base.text.trim() }, draft)) return entry.revision;
}

// Consume one shared revision under the same lock as edits. Never wait for HTTP here.
export async function claimDraft(id: string, expected: Content, ready: () => boolean, dispatch: (uuid: string) => boolean) {
  // Also cover older inline drafts and pictures restored after take-back.
  for (const image of expected.images) await stagePicture(image.data);
  return write(id, waiting => {
    if (!ready() || !sameDraft(current(id), expected)) return false;
    const uuid = savedId(id, { ...expected, text: expected.text.trim() }) ?? crypto.randomUUID();
    // A full outbox must leave the shared record and the composer untouched.
    if (!dispatch(uuid)) return false;
    const empty = { text: "", images: [] };
    save(id, empty, waiting);
    update(id, empty);
    return true;
  }, true);
}

/**
 * Closing right after Enter can keep the outbox record but lose the removal of its draft. Clears that draft only while it
 * is still the very revision that was sent. Any later edit is a new message and stays.
 */
export function retireSent(id: string, uuid: string, sent: Content) {
  return write(id, waiting => {
    // A queued edit may not have a new revision yet. Trimming it for the
    // wire can hide a new line the user just started in this window.
    if (edited.has(id)) return false;
    const draft = current(id);
    const text = draft.text.trim();
    if (interrupted[id] || incomplete[id] !== undefined || !sameDraft({ ...draft, text }, sent) || savedId(id, { ...draft, text }) !== uuid) return false;
    const empty = { text: "", images: [] };
    save(id, empty, waiting);
    update(id, empty);
    receivers.get(id)?.("", []);
    return true;
  });
}

export function keep(id: string, text: string, images: Picture[] = []) {
  if (!sameDraft(current(id), { text, images })) {
    edited.add(id);
    preparePictures(images);
  }
  const previous = pictures[id] ?? [];
  if (images.some((image, i) => image.data !== previous[i]?.data || image.media !== previous[i]?.media)) markEdit(id, "styrImages");
  update(id, { text, images });
  // An emptied draft is done with. The same words written again are a new message.
  if (id === "new" && !creating && !text && !images.length) attempt = undefined;
  unsaved.add(id);
  if (!text && !images.length && stored.has(id) && !(id === "new" && creating)) markEdit(id, "styrCleared");
  return write(id, waiting => save(id, current(id), waiting), id === "new" && !!creating);
}

// Only a digest, so the message is not stored twice. The UUID in it keeps equal messages from having equal digests.
async function digestOf(uuid: string, { text, images }: Content, settings: unknown[]) {
  const request = JSON.stringify([uuid, text, images.map(p => [p.media, p.data]), settings]);
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(request));
  return Array.from(new Uint8Array(digest), b => b.toString(16).padStart(2, "0")).join("");
}

/**
 * Saves the first message before it is sent and gives its UUID, or null when it could not be saved. The very same request
 * as the last unconfirmed one keeps that UUID, so the server can give back the thread it already made.
 */
export async function beginCreation(text: string, images: Picture[], settings: unknown[]) {
  // At once. What is written while the digest is made is the next draft.
  creating = { text, images };
  update("new", { text: "", images: [] });
  const before = attempt;
  const revision = savedId("new", creating);
  const known = !!before && before.digest === await digestOf(before.uuid, creating, settings);
  // New threads also have a destination, model and permission mode. Bind the attempt
  // to those settings so simultaneous starts in different folders cannot share an ID.
  let uuid: string = crypto.randomUUID();
  if (known) uuid = before.uuid;
  else if (revision) {
    const hex = await digestOf(revision, { text, images }, settings);
    uuid = [hex.slice(0, 8), hex.slice(8, 12), "8" + hex.slice(13, 16), "a" + hex.slice(17, 20), hex.slice(20, 32)].join("-");
  }
  attempt = known ? before : { uuid, digest: await digestOf(uuid, { text, images }, settings) };
  const draft = current("new");
  if (await keep("new", draft.text, draft.images)) return { uuid, known };
  // Not sent, so the one before it is still the last.
  attempt = before;
  return null;
}

/** With `settled` the UUID is used up, and the next first message gets a new one. */
export function endCreation(settled = false) {
  creating = undefined;
  if (settled) attempt = undefined;
}

// Read the latest text and pictures inside the destination lock. A keystroke can arrive
// between the server's acknowledgement and this lock being granted.
export async function transferNewDraft(id: string) {
  const moved = await write(id, waiting => {
    const draft = current("new");
    if (!draft.text && !draft.images.length) return true;
    // A retry can reopen an existing thread. Never combine unrelated unsent messages.
    const destination = current(id);
    if (destination.text || destination.images.length || incomplete[id] !== undefined) return false;
    save(id, draft, waiting);
    update(id, draft);
    return true;
  });
  // Even when the destination is full or changed, retire the confirmed first message.
  const next = current("new");
  if (moved || (!next.text && !next.images.length)) {
    if (await keep("new", "")) return "done";
    if (!next.text && !next.images.length && draftChanged("new")) return "done";
    return "unsaved";
  }
  return await keep("new", next.text, next.images) ? "separate" : "unsaved";
}

export async function prepareWithdrawal(id: string, entry: Withdrawal) {
  for (const image of entry.images) await stagePicture(image.data);
  return write(id, waiting => save(id, current(id), [...waiting.filter(w => w.uuid !== entry.uuid), entry]));
}

export function hasWithdrawals(id: string, uuid?: string) {
  return uuid === undefined ? pending.has(id) : !!pending.get(id)?.some(w => w.uuid === uuid);
}

/** With `expected`, only that saved copy is settled. A newer one of the same message can come before the lock is granted. */
export function settleWithdrawal(id: string, uuid: string, removed: boolean, expected?: Withdrawal) {
  return write(id, waiting => {
    const entry = waiting.find(w => w.uuid === uuid);
    if (!entry || (expected && entry !== expected)) return true;
    const draft = removed ? prepend(entry, current(id)) : current(id);
    save(id, draft, waiting.filter(w => w.uuid !== uuid));
    if (removed) {
      update(id, draft);
      receivers.get(id)?.(draft.text, draft.images);
    }
    return true;
  });
}

/** `items` must be one whole answer from the server. With news applied it can show half a move, where the message is missing. */
export async function reconcileWithdrawals(id: string, items: Item[], receipt: (uuid: string) => Promise<boolean>, active?: Set<string>) {
  for (const entry of pending.get(id) ?? []) {
    const { uuid } = entry;
    if (active?.has(uuid)) continue;
    const item = items.find(i => i.kind === "user" && i.uuid === uuid);
    // Cancellation briefly shows "failed" before the DELETE commits. A retry also removes
    // the old UUID, so even a missing item requires a receipt.
    if (item?.kind === "user" && item.status !== "read") continue;
    const removed = !item && await receipt(uuid);
    if (!pending.get(id)?.includes(entry)) continue;
    if (!await settleWithdrawal(id, uuid, removed, entry)) return false;
  }
  return true;
}

export const answersTo = (id: string, request: string) => begun.get(id)?.find(b => b.request === request);
const otherAnswers = (id: string, request: string) => (begun.get(id) ?? []).filter(b => b.request !== request);

/**
 * Turns the draft into an answer in one storage operation. Only for the dispatch of `claimDraft`, which holds the lock.
 * False leaves the draft and the earlier answers as they were. `seen` is the `changesTo` the user could see.
 */
export function claimAnswer(id: string, answer: Begun, seen = changesTo(id)) {
  if (seen !== changesTo(id)) return false;
  try {
    return save(id, { text: "", images: [] }, pending.get(id) ?? [], [...otherAnswers(id, answer.request), answer]);
  } catch {
    return false;
  }
}

/**
 * Saves answers beside a draft from another window, which this window does not show and must not replace. `words` go first
 * in that draft. Only under the draft's lock.
 */
function saveBeside(id: string, words: string[], answers: Begun[]) {
  const raw = localStorage.getItem(prefix + id);
  const record = raw ? JSON.parse(raw) : { text: "", images: [], pending: [] };
  const text = [...words, record.text].filter(Boolean).join("\n");
  localStorage.setItem(prefix + id, JSON.stringify({ ...record, text, answers, revision: crypto.randomUUID() }));
  shared.set(id, JSON.stringify(answers));
  begun.set(id, answers);
  return true;
}

/**
 * Keeps a chosen option. This window remembers it even if it cannot be saved. False, and nothing is kept, when another
 * window has changed the answers since `seen`: the user has to see them first.
 */
export async function keepAnswer(id: string, answer: Begun, seen = changesTo(id)) {
  if (seen !== changesTo(id)) return false;
  begun.set(id, [...otherAnswers(id, answer.request), answer]);
  if (!prefix) return true;
  try {
    await navigator.locks.request(prefix + id, () => {
      const changed = draftChanged(id);
      if (seen !== changesTo(id)) return;
      const answers = [...otherAnswers(id, answer.request), answer];
      if (!changed) save(id, current(id), pending.get(id) ?? [], answers);
      else if (!moved.has(id)) saveBeside(id, [], answers);
    });
  } catch {
    // Not saved, but remembered here.
  }
  return seen === changesTo(id);
}

/** Drops answers and gives the user's own words among them back to the draft, in one storage operation. */
function giveBack(id: string, words: string[], waiting: Withdrawal[], answers: Begun[]) {
  const draft = prepend({ text: words.join("\n"), images: [] }, current(id));
  save(id, draft, waiting, answers);
  if (words.length) {
    update(id, draft);
    receivers.get(id)?.(draft.text, draft.images);
  }
  return true;
}

/** Takes back the answer to one question, or one that was not taken. Its words are in the message box afterwards. The others stay. */
export async function returnAnswer(id: string, request: string, question: string) {
  const without = () => {
    const answer = answersTo(id, request);
    // Settled already, when the request closed.
    if (!answer || !Object.hasOwn(answer.given, question)) return;
    const { [question]: words, ...given } = answer.given;
    const own = answer.own.includes(question);
    const left: Begun = { request, given, own: answer.own.filter(q => q !== question) };
    // The server can still turn out to have it.
    if (own && answer.sent === question) left.back = [question, words];
    return {
      words: own ? [words] : [],
      answers: [...otherAnswers(id, request), ...(Object.keys(given).length || left.back ? [left] : [])],
    };
  };
  const saved = await write(id, waiting => {
    const next = without();
    return !next || giveBack(id, next.words, waiting, next.answers);
  }) || await navigator.locks.request(prefix + id, () => {
    const next = without();
    return !next || (draftChanged(id) && !moved.has(id) && saveBeside(id, next.words, next.answers));
  }).catch(() => false);
  const next = without();
  if (saved || !next) return true;
  // Move them in this window all the same, like any edit that could not be saved. An answer left
  // here would give its words back a second time when the request closes.
  begun.set(id, next.answers);
  moved.add(id);
  if (next.words.length) await returnDraft(id, next.words[0], []);
  return true;
}

/**
 * Lets go of answers whose request has closed. Words the thread does not show with the request go back to the draft.
 * With `whole`, `items` is the full history and a request missing from it has closed too. False when words remain to be saved.
 */
export async function settleAnswers(id: string, items: Item[], whole = false) {
  let all = true;
  for (const { request } of begun.get(id) ?? []) {
    const ask = items.find(i => i.kind === "ask" && i.request === request);
    if (ask?.kind === "ask" ? ask.status === "open" : !whole) continue;
    const shown: Record<string, string> = (ask?.kind === "ask" && ask.answer?.answers) || {};
    const input = ask?.kind === "ask" ? ask.input : {};
    const lost = () => {
      const answer = answersTo(id, request);
      if (!answer) return [];
      return answer.own.filter(q => !arrived(input, shown, answer.given, q)).map(q => answer.given[q]);
    };
    const saved = await write(id, waiting => {
      const answer = answersTo(id, request);
      if (!answer) return true;
      const words = answer.back && arrived(input, shown, { ...answer.given, [answer.back[0]]: answer.back[1] }, answer.back[0]) ? answer.back[1] : undefined;
      const { text, images } = current(id);
      if (words !== undefined && (text === words || text.startsWith(words + "\n"))) {
        // The server had them after all, so they are not unsent.
        const draft = { text: text.slice(words.length + 1), images };
        update(id, draft);
        receivers.get(id)?.(draft.text, draft.images);
      }
      return giveBack(id, lost(), waiting, otherAnswers(id, request));
    });
    if (!saved && lost().length) all = false;
  }
  return all;
}

/**
 * Takes in what an earlier version, or this one under an earlier key, saved for a thread. `moved` runs right after it is
 * saved, under the same lock, and lets go of the old copy. With `join` it goes before a draft that is there already, and
 * without it that draft is "newer" and nothing changes.
 */
export async function adopt(id: string, old: Saved, join: boolean, still: () => boolean, moved: () => void): Promise<"done" | "newer" | "failed"> {
  for (const image of [...old.images, ...old.pending.flatMap(p => p.images)]) await stagePicture(image.data);
  let newer = false;
  const saved = await write(id, waiting => {
    // Another window was first.
    if (!still()) return true;
    const own = current(id);
    const has = (c: Content) => !!(c.text || c.images.length);
    // Also the same words, when the window was closed between saving them here and letting go of the old copy.
    const add = has(old) && !sameDraft(own, old);
    if (add && !join && (has(own) || incomplete[id] !== undefined || interrupted[id] || localCopies[id])) {
      newer = true;
      return false;
    }
    const draft = add ? prepend(old, own) : own;
    if (id === "new" && !has(own)) attempt ??= old.attempt;
    const answers = begun.get(id) ?? [];
    save(id, draft, [...waiting, ...old.pending.filter(p => !waiting.some(w => w.uuid === p.uuid))],
      [...answers, ...(old.answers ?? []).filter(b => !answers.some(a => a.request === b.request))]);
    if (add) {
      update(id, draft);
      receivers.get(id)?.(draft.text, draft.images);
    }
    moved();
    return true;
  });
  return newer ? "newer" : saved ? "done" : "failed";
}

export function receiveDraft(id: string, receive: (text: string, images: Picture[]) => void) {
  receivers.set(id, receive);
  return () => { if (receivers.get(id) === receive) receivers.delete(id); };
}

export function returnDraft(id: string, text: string, images: Picture[]) {
  const draft = prepend({ text, images }, current(id));
  const saved = keep(id, draft.text, draft.images);
  receivers.get(id)?.(draft.text, draft.images);
  return saved;
}
