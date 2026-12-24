import { forgetSaved, isSaved, remember, restart, restore } from "./outbox";
import * as native from "./native";
import { live } from "./live.svelte";
import { take, type Talk } from "./talk";
import { progress } from "./answers";
import { arrived, told } from "./request";
import type { AskItem, Conversation, Engine, Item, Json, News, Thread, UserItem } from "./types";
import { beginCreation, endCreation, transferNewDraft, recoveredFirst, openDrafts, hasWithdrawals, prepareWithdrawal, settleWithdrawal, reconcileWithdrawals, retireSent, sameDraft, settleAnswers, answersTo, claimAnswer, draftChanged, drafts, keepAnswer, returnAnswer, type Begun } from "./drafts.svelte";
import { Undo } from "./undo.svelte";
import { brief } from "./limit";
import { found, recover } from "./earlier.svelte";
import { byNeed, shelf, TESTS, wants } from "./words";
import { version } from "../../package.json";

export interface Picture {
  media: string;
  /** base64, without the `data:` part. */
  data: string;
}
/** A message on its way: shown at once, gone when the server has it. */
export interface Outgoing {
  slot?: string;
  takenBack?: boolean;
  uuid: string;
  text: string;
  images: Picture[];
  error: string | null;
}
const AWAY = "Styr is not responding";
// The server supplies error text only. Never dismiss a different archive error.
const WAITING_TO_ARCHIVE = "A message is waiting. Take it back or wait until the agent has read it.";
type InThread = Extract<News, { thread: string }>;

class Rejected extends Error {
  /** Set when the server could not find out if a terminal has the conversation, and the user has to say. */
  unchecked = false;
}

// A malformed user row must never look like a missing message.
function withdrawalSnapshot(talk: Talk): Item[] {
  const error = "Incomplete thread history.";
  if (!Number.isSafeInteger(talk?.rev) || talk.rev < 0 || !Array.isArray(talk.items)) throw new Error(error);
  for (const item of talk.items) {
    if (!Number.isSafeInteger(item?.id) || typeof item.kind !== "string" || !item.kind) throw new Error(error);
    if (item.kind !== "user") continue;
    if (typeof item.uuid !== "string" || !item.uuid || /\s/.test(item.uuid) || typeof item.status !== "string" || !item.status) throw new Error(error);
  }
  return [...talk.items];
}

class Styr {
  threads = $state<Record<string, Thread>>({});
  folders = $state<string[]>([]);
  /** Kept between starts, so names and commands are there before Claude Code has said them again. */
  engine = $state<Engine | null>(JSON.parse(localStorage.getItem("engine") ?? "null"));
  limit = $state<Json>(null);
  hasClaude = $state(true);
  decisionIds = $state(false);
  /** An older server cannot tell what a thread changed. */
  changesKnown = $state(false);
  undo = new Undo((method, path, body) => this.call(method, path, body));
  /** Whether this server can move conversations to and from a terminal. */
  canMove = $state(false);
  /** Messages the user can send by saying that no terminal has the conversation, by uuid. */
  unchecked = $state<Record<string, boolean>>({});
  /** The server's own version, when it is not the window's. One of them was replaced without the other. */
  otherVersion = $state<string | null>(null);
  link = $state<"connecting" | "on" | "lost">("connecting");
  problem = $state<string | null>(null);
  /** Why the program cannot find the server right now, in its own words. */
  away = $state<string | null>(null);
  /** The open thread. Null is the page for a new one. */
  current = $state<string | null>(null);
  talks = $state<Record<string, Talk>>({});
  historyIssue = $state<Record<string, "failed" | "retrying" | "manual">>({});
  outbox = $state<Record<string, Outgoing[]>>({});
  /** Keeps the open thread where it is in the list until the user leaves it. */
  held = $state<string | null>(null);
  /** Set while a thread is opened to read an answer nobody has seen, so it opens at its start. */
  fresh: string | null = null;
  /** Where the user was in each thread they left; nothing means at the end. */
  places = new Map<string, { first: number; key: number; offset: number; top: number; most: number; until?: number }>();
  rememberPlace?: () => void;
  /** Words to go to in the thread that opens, after a search. */
  seek = $state("");
  /** A narrow window has room for one pane at a time. True while the list covers the chat. */
  listing = $state(false);
  /** The open thread, when its end came on the screen under the list. */
  #covered: string | null = null;
  toast = $state<{ text: string; undo?: () => void; archiveQueue?: { thread: string; withdrawn: string[] } } | null>(null);

  thread = $derived(this.current ? this.threads[this.current] : undefined);
  list = $derived(Object.values(this.threads).sort((a, b) => b.updated - a.updated));

  /** Where the key may go. Null from the moment the line breaks until the program has found the server again. */
  #server: native.Server | null = { port: 0, token: "" };
  /** The key this window's drafts belong to. */
  #token = "";
  #finding: Promise<native.Server> | null = null;
  #scope = "";
  #recovered = false;
  #creating = false;
  /** The user was just told that the first message may be in its old thread. The next send is a new message. */
  #warned = false;
  #withdrawing = new Set<string>();
  /** The requests this window has answered. The tab also remembers the latest one through a reload. */
  #answered = new Set<string>();
  #ready = false;
  /** Goes up when the line breaks and at each hello. An answer asked for under an older number is not taken in. */
  #generation = 0;
  /** The thread from last time has been opened again. */
  #opened = false;
  #queue: News[] = [];
  #loading = new Map<string, InThread[]>();
  #refresh = new Set<string>();
  #more: InThread[] = [];
  #frame = 0;
  #toastTimer = 0;

  async start() {
    try {
      this.#server = await this.#find();
      this.#token = this.#server.token;
      const scope = await openDrafts(this.#token);
      this.#scope = scope;
      this.outbox = restore(scope);
      // Not waited for: another window can hold a draft. Until it is cleared, `send` recognizes the message.
      for (const [id, out] of Object.entries(this.outbox)) for (const o of out) void retireSent(id, o.uuid, o);
    } catch (e) {
      this.problem = e instanceof Error ? e.message : String(e);
      return;
    }
    this.#connect(this.#server, 200);
    if (recoveredFirst) this.say("Draft restored. Check whether the thread already exists before sending again.");
  }

  // ---- The line to the server ----

  /** Asks the program for the server. It only names one it has just checked. Whoever asks meanwhile shares the answer. */
  #find(): Promise<native.Server> {
    return (this.#finding ??= native.server().finally(() => (this.#finding = null)));
  }

  #connect(server: native.Server, retry: number) {
    this.#server = server;
    const ws = new WebSocket(`ws://127.0.0.1:${server.port}/ws`);
    let heard = Date.now();
    const alive = setInterval(() => Date.now() - heard > 50_000 && ws.close(), 10_000);
    ws.onopen = () => ws.send(server.token);
    ws.onmessage = (e) => {
      heard = Date.now();
      const news: News = JSON.parse(e.data);
      if (news.t === "hello") {
        retry = 200;
        void this.load().catch(() => ws.close());
      } else if (news.t !== "beat") this.hear(news);
    };
    ws.onclose = () => {
      clearInterval(alive);
      // Anyone can have the port by now.
      this.#server = null;
      this.link = "lost";
      this.#ready = false;
      this.#queue = [];
      this.#renew();
      this.#reconnect(retry);
    };
  }

  /** The server may have been started again, with another port. Never falls back to the old one: it waits and asks again. */
  #reconnect(retry: number) {
    setTimeout(async () => {
      const next = Math.min(retry * 2, 4000);
      let server: native.Server;
      try {
        server = await this.#find();
      } catch (e) {
        this.away = e instanceof Error ? e.message : String(e);
        this.#reconnect(next);
        return;
      }
      this.away = null;
      if (server.token !== this.#token) {
        this.problem = "The server changed. Reopen Styr to load its drafts.";
        return;
      }
      this.#connect(server, next);
    }, retry);
  }

  /** Leaves every unanswered read and undrawn text behind. The server may have started over with lower revisions. */
  #renew(): number {
    this.#loading.clear();
    this.#refresh.clear();
    this.#more = [];
    if (this.#frame) cancelAnimationFrame(this.#frame);
    this.#frame = 0;
    return ++this.#generation;
  }

  async load() {
    // What was asked for before hello may miss news from before this line was listening.
    const generation = this.#renew();
    const s = await this.call("GET", "/api/state");
    if (generation !== this.#generation) return;
    this.threads = Object.fromEntries(s.threads.map((t: Thread) => [t.id, t]));
    this.folders = s.folders;
    if (s.engine) this.engine = s.engine;
    this.limit = s.limit;
    this.hasClaude = s.claude;
    this.decisionIds = s.decision_ids === 1;
    this.changesKnown = s.changes === 1;
    this.undo.start(s.undo === 1);
    this.canMove = s.terminal === 1;
    this.otherVersion = typeof s.version === "string" && s.version !== version ? s.version : null;
    // Kept on the screen until it is read again. No message follows on -1, so none is taken for old or added to it.
    const kept = this.current && this.talks[this.current];
    this.talks = this.current && kept ? { [this.current]: live({ rev: -1, items: kept.items }) } : {};
    this.historyIssue = {};
    this.#ready = true;
    this.link = "on";
    // Not waited for. What comes back goes to the message box also when it is open.
    void this.#recoverEarlier(s.new_key === true);
    for (const news of this.#queue.splice(0)) this.hear(news);
    if (this.current) await this.#read(this.current);
    else if (!this.#opened && this.threads[localStorage.open] && !this.threads[localStorage.open].archived) this.open(localStorage.open);
    this.#opened = true;
  }

  /** The only place a request gets the key. While the line is broken each one waits for the program to find the server. */
  async #fetch(path: string, init: RequestInit = {}): Promise<Response> {
    const server = this.#server ?? (await this.#find());
    if (server.token !== this.#token) throw new Error(AWAY);
    return fetch(`http://127.0.0.1:${server.port}${path}`, { ...init, headers: { authorization: `Bearer ${server.token}`, ...init.headers } });
  }

  /** Text and messages that an earlier version, or this one under a lost key, saved out of sight. Once per window. */
  async #recoverEarlier(newKey: boolean) {
    if (this.#recovered || !this.#scope) return;
    this.#recovered = true;
    const { box, first } = await recover(this.#scope, (id) => Object.hasOwn(this.threads, id), newKey);
    for (const [id, messages] of Object.entries(box)) {
      this.outbox[id] = [...messages, ...(this.outbox[id] ?? [])];
      // Its history may have been read before they came back.
      if (this.talks[id]?.rev >= 0) void this.#arrived(id, this.talks[id].items, true);
    }
    const lost = newKey && !this.#toldOfKey();
    if (lost) this.say("Styr had lost its key and made a new one. Check your drafts. Any that Styr cannot place are under New thread.");
    else if (found.new) this.say("Styr found unsent text from earlier. Open New thread to choose what to do with it.");
    else if (first) this.say("Draft restored. Check whether the thread already exists before sending again.");
  }

  /** Whether this browser profile has been told about the server's new key. Remembers that it now has. */
  #toldOfKey(): boolean {
    try {
      const key = "styr-new-key:" + this.#scope;
      if (localStorage.getItem(key)) return true;
      localStorage.setItem(key, "told");
    } catch {
      // Told again next time.
    }
    return false;
  }

  /** `body` goes as JSON, except sound, which goes as it is. */
  async call(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<any> {
    const sound = body instanceof Int16Array ? (body as Int16Array<ArrayBuffer>) : undefined;
    const r = await this.#fetch(path, {
      method,
      headers: body && !sound ? { "content-type": "application/json" } : {},
      body: sound ?? (body ? JSON.stringify(body) : undefined),
      signal,
    }).catch(() => {
      throw new Error(AWAY);
    });
    const said = await r.json().catch(() => ({}));
    if (!r.ok) {
      // Older servers identify this queue warning by its Swedish text.
      const legacy = "Ett meddelande väntar. Ta tillbaka det eller vänta tills agenten har läst det.";
      const no = new Rejected(said.error === legacy ? WAITING_TO_ARCHIVE : (said.error ?? `Styr returned ${r.status}`));
      no.unchecked = said.unchecked === "terminal";
      throw no;
    }
    return said;
  }

  /** Like `call`, for a button: what went wrong is shown to the user. */
  async #ask(method: string, path: string, body?: unknown, archiveId?: string): Promise<boolean> {
    try {
      await this.call(method, path, body ?? {});
      return true;
    } catch (e) {
      const message = (e as Error).message;
      this.say(message, undefined, message === WAITING_TO_ARCHIVE ? archiveId : undefined);
      return false;
    }
  }

  files(cwd: string, q: string): Promise<string[]> {
    return this.call("GET", `/api/files?${new URLSearchParams({ cwd, q })}`).catch(() => []);
  }

  /** The server stops reading when `signal` hangs up. */
  search(q: string, signal: AbortSignal): Promise<Record<string, string>> {
    return this.call("GET", `/api/search?${new URLSearchParams({ q })}`, undefined, signal).catch(() => ({}));
  }

  /** What a thread changed, with the lines or only how many. The server stops reading when `signal` hangs up. */
  changes(id: string, lines: boolean, signal: AbortSignal): Promise<Json> {
    return this.call("GET", `/api/threads/${id}/changes${lines ? "?lines=true" : ""}`, undefined, signal);
  }

  async #picture(id: number): Promise<Blob> {
    const r = await this.#fetch(`/api/images/${id}`);
    if (!r.ok) throw new Error("Could not load image");
    return r.blob();
  }
  picture = async (id: number): Promise<string> => URL.createObjectURL(await this.#picture(id));

  /** A sent picture as it was before it was sent, to be sent again. */
  async pictureData(id: number): Promise<Picture> {
    const blob = await this.#picture(id);
    const read = new FileReader();
    const data = await new Promise<string>((ok, no) => {
      read.onload = () => ok(read.result as string);
      read.onerror = () => no(read.error);
      read.readAsDataURL(blob);
    });
    return { media: blob.type, data: data.slice(data.indexOf(",") + 1) };
  }

  /** Takes in one message from the server. */
  hear(news: News) {
    if (!this.#ready) {
      this.#queue.push(news);
      return;
    }
    if (news.t === "more") {
      // Text comes in many small pieces; drawing them once per frame is as fast as an eye can see.
      this.#more.push(news);
      if (!this.#frame) this.#frame = requestAnimationFrame(() => this.#flush());
      return;
    }
    this.#flush();
    if (news.t === "engine") {
      this.engine = news.data;
      localStorage.setItem("engine", JSON.stringify(news.data));
    } else if (news.t === "limit") this.limit = news.data;
    else if (news.t === "thread" || news.t === "item" || news.t === "drop") {
      if (news.t === "thread") this.#changed(news.data);
      if (news.t === "thread" && news.undo) this.undo.hear(news.thread, news.undo);
      this.#put(news);
    }
  }

  #flush() {
    if (this.#frame) cancelAnimationFrame(this.#frame);
    this.#frame = 0;
    for (const news of this.#more.splice(0)) this.#put(news);
  }

  #put(news: InThread) {
    const waiting = this.#loading.get(news.thread);
    if (waiting) {
      waiting.push(news);
      return;
    }
    // After one event-driven retry, leave a persistent failure to the user.
    if (this.historyIssue[news.thread]) {
      if (this.historyIssue[news.thread] === "failed") void this.retryHistory(news.thread);
      return;
    }
    if (news.t === "drop" && hasWithdrawals(news.thread)) void this.#read(news.thread);
    const talk = this.talks[news.thread];
    if (!talk) return;
    const open = news.t === "item" && news.item.kind === "ask" ? openQuestions(talk.items) : [];
    if (take(talk, news) === "gap") void this.#read(news.thread);
    if (news.t === "item" && news.item.kind === "user") void this.#arrived(news.thread, [news.item]);
    if (news.t === "item" && news.item.kind === "ask") void this.#settle(news.thread, [news.item], open);
  }

  #changed(t: Thread) {
    const before = this.threads[t.id];
    this.threads[t.id] = t;
    if (t.id === this.current && before && shelf(before) === "working") this.held = t.id;
    const tests = t.pr?.checks;
    if (before?.pr && before.pr.state !== "MERGED" && before.pr.checks !== tests && (tests === "passed" || tests === "failed")) void native.notify(t.title, TESTS[tests]).catch(() => {});
    // Sent by hand before that time, it is no news.
    if (before?.limit?.wait && !t.limit && t.state === "working" && Date.now() >= (before.limit.at ?? Infinity)) {
      void native.notify(t.title, "The usage limit opened. Styr continued this thread.").catch(() => {});
    }
    if (before && shelf(before) === "working" && shelf(t) === "you") {
      const body = t.state === "needs_you" ? wants(t) : t.limit ? brief(t.limit) : t.state === "failed" ? "Stopped by an error" : "New reply";
      void native.notify(t.title, body).catch(() => {});
    }
  }

  historyReady(id: string) {
    return this.link === "on" && !this.historyIssue[id] && this.talks[id]?.rev >= 0;
  }

  retryHistory(id: string) {
    if (this.link === "on" && this.historyIssue[id]) return this.#read(id);
  }

  async #read(id: string, retryGap = true): Promise<void> {
    if (this.#loading.has(id)) return;
    const retrying = !!this.historyIssue[id];
    if (retrying) this.historyIssue[id] = "retrying";
    const waiting: InThread[] = [];
    this.#loading.set(id, waiting);
    // After a reconnect the entry is gone, or belongs to a newer read.
    const stale = () => this.#loading.get(id) !== waiting;
    let dropped = false;
    try {
      const talk: Talk = await this.call("GET", `/api/threads/${id}`);
      if (stale()) return;
      if (!Array.isArray(talk?.items)) throw new Error("Incomplete thread history.");
      // The server answers under the thread's lock. `take` below can stop between a move's drop and its item.
      const snapshot = hasWithdrawals(id) ? withdrawalSnapshot(talk) : null;
      for (const news of waiting) {
        if (snapshot && news.t === "drop" && news.rev > talk.rev) {
          dropped ||= talk.items.some((i) => i.id === news.id && i.kind === "user" && hasWithdrawals(id, i.uuid));
        }
        if (take(talk, news) !== "gap") continue;
        if (!retryGap) throw new Error("Thread out of sync. Reopen the window.");
        this.#refresh.add(id);
        return;
      }
      const open = openQuestions(this.talks[id]?.items ?? []);
      this.talks[id] = live(talk);
      delete this.historyIssue[id];
      // Image checks can take a network round trip. Let new socket events apply meanwhile.
      if (snapshot) void this.#recover(id, snapshot);
      void this.#settle(id, talk.items, open, true);
      // Return the promise so finally releases the history buffer before image IO finishes.
      return this.#arrived(id, talk.items, true);
    } catch (e) {
      // A discarded replay cannot request another read through its buffered drops.
      dropped = false;
      if (this.link === "on" && !stale()) {
        this.historyIssue[id] = retrying ? "manual" : "failed";
        this.say((e as Error).message);
      }
    } finally {
      if (!stale()) {
        this.#loading.delete(id);
        if (this.#refresh.delete(id)) await this.#read(id, false);
        // Only a new drop of a saved message, after the snapshot, asks for another one.
        else if (dropped) await this.#read(id, retryGap);
      }
    }
  }

  async #receipt(id: string, uuid: string) {
    const receipt = await this.call("GET", `/api/threads/${id}/withdraw?${new URLSearchParams({ uuid })}`);
    if (typeof receipt.withdrawn !== "boolean") throw new Error("Missing withdrawal receipt.");
    return receipt;
  }

  async #withdrawn(id: string, uuid: string): Promise<boolean> {
    return (await this.#receipt(id, uuid)).withdrawn;
  }

  async #confirmedRow(id: string, items: Item[], uuid: string, out?: Outgoing) {
    const find = (key: string) => items.find((item): item is UserItem => item.kind === "user" && item.uuid === key);
    const original = find(uuid);
    if (original) return original;
    // Send now replaces the UUID. Missing or older receipts prove nothing.
    const receipt = await this.#receipt(id, uuid).catch(() => null);
    if (out && receipt?.withdrawn === true && !("replacement" in receipt)) {
      out.takenBack = true;
      out.error = "The server confirmed a withdrawal for this ID. Check other drafts before sending again.";
    }
    if (receipt?.withdrawn === false && typeof receipt.replacement === "string" && receipt.replacement.trim()) {
      return find(receipt.replacement);
    }
  }

  /** `open` are the questions this window showed as open until now. */
  async #settle(id: string, items: Item[], open: string[], whole = false) {
    const elsewhere = items.some((i) => i.kind === "ask" && i.what === "question" && i.status === "answered" &&
      (open.includes(i.request) || answersTo(id, i.request)?.own.some((q) => !arrived(i.input, i.answer?.answers ?? {}, answersTo(id, i.request)!.given, q))) && !this.#mine(i.request));
    const before = drafts[id] ?? "";
    const saved = await settleAnswers(id, items, whole);
    const what = elsewhere ? "This question was answered in another window. " : "";
    if (!saved) this.say(what + (what ? "Your own words are saved. " : "") + "Check other windows and available space, then reopen Styr to restore your answer.");
    else if (what && (drafts[id] ?? "").length > before.length) this.say(what + "Your own words are back in the message box.");
    else if (what && id === this.current) this.say(what.trim());
  }

  #mine(request: string) {
    try {
      return this.#answered.has(request) || sessionStorage.getItem("answered") === request;
    } catch {
      return false;
    }
  }

  /**
   * Answers one question in a request, and sends all of them after the last one. `seen` is the `changesTo` the user
   * could see. False when the user's own words could not be taken, and then nothing has changed. They may otherwise be
   * left to this: if the server did not get them, they go back to the draft.
   */
  reply(id: string, ask: AskItem, text: string, own: boolean, seen: number): false | Promise<boolean> {
    const { request } = ask;
    const saved = answersTo(id, request);
    const { questions, given, at, sent } = progress(ask, saved);
    if (sent !== undefined) return false;
    const question = questions[at].key;
    const said: Begun = { request, given: { ...given, [question]: text }, own: [...(saved?.own ?? []).filter((q) => q !== question), ...(own ? [question] : [])] };
    const whole = questions.every((q) => q.key in said.given);
    if (!whole) return own ? claimAnswer(id, said, seen) && Promise.resolve(true) : keepAnswer(id, said, seen);
    said.sent = question;
    said.attempt = crypto.randomUUID();
    let decide!: (go: boolean | Promise<boolean>) => void;
    const taken = new Promise<boolean>((resolve) => (decide = resolve));
    // Whoever sees these answers waits for this lock before they decide that the answers never arrived. So get in line
    // before anyone can see them. A closed window lets go of it.
    const sending = navigator.locks.request("answer:" + request, async () => {
      if (!await taken) return;
      draftChanged(id); // Takes in what other windows have saved.
      if (answersTo(id, request)?.attempt !== said.attempt) return;
      this.#answered.add(request);
      try {
        sessionStorage.setItem("answered", request);
      } catch {
        // Only for the words in a notice.
      }
      await this.answer(id, { request, choice: "allow", answers: told(questions, said.given) });
    });
    if (own && !claimAnswer(id, said, seen)) {
      decide(false);
      return false;
    }
    decide(own || keepAnswer(id, said, seen));
    void this.confirm(id, request, question);
    return sending.then(() => taken);
  }

  /** Finds out what became of answers that were sent, by this window or another one, and gives back what the server never got. */
  async confirm(id: string, request: string, sent = answersTo(id, request)?.sent) {
    // Only this set. The user may have sent another one by the time it is this one's turn.
    const { attempt } = answersTo(id, request) ?? {};
    const waits = () => sent !== undefined && answersTo(id, request)?.attempt === attempt && Object.hasOwn(answersTo(id, request)?.given ?? {}, sent);
    try {
      await navigator.locks.request("answer:" + request, async () => {
        if (!waits()) return;
        const { items }: Talk = await this.call("GET", `/api/threads/${id}`);
        const ask = items.find((i): i is AskItem => i.kind === "ask" && i.request === request);
        // Open with an answer means that it is on its way to the agent. The thread tells when it is there.
        if (ask?.status === "open") {
          if (!ask.answer && waits()) await returnAnswer(id, request, sent!);
        } else await this.#settle(id, items, [], true);
      });
    } catch {
      // With the line down, the card asks again when the thread has been read.
      if (this.link === "on" && waits()) setTimeout(() => void this.confirm(id, request, sent), 2000);
    }
  }

  async #recover(id: string, items: Item[]) {
    try {
      const ok = await reconcileWithdrawals(id, items, uuid => this.#withdrawn(id, uuid), this.#withdrawing);
      if (!ok) this.say("Check other windows and available space, then reopen Styr to restore the saved message.");
    } catch {
      this.say("Could not verify the withdrawal. The saved copy will be checked on reconnect.");
    }
  }

  // A repeated UUID can return HTTP 200 without inserting this content. Only the
  // requested thread's own user row and its stored image bytes confirm delivery.
  async #matches(item: UserItem, message: Pick<Outgoing, "text" | "images">) {
    if (item.text !== message.text || !Array.isArray(item.images) || item.images.length !== message.images.length) return false;
    try {
      for (const [i, id] of item.images.entries()) {
        if (!Number.isSafeInteger(id)) return false;
        const picture = await this.pictureData(id);
        if (picture.media !== message.images[i].media || picture.data !== message.images[i].data) return false;
      }
      return true;
    } catch {
      return false;
    }
  }

  async #arrived(id: string, items: Item[], history = false) {
    for (const out of this.outbox[id] ?? []) {
      const row = history ? await this.#confirmedRow(id, items, out.uuid, out)
        : items.find((item): item is UserItem => item.kind === "user" && item.uuid === out.uuid);
      if (!row) continue;
      if (await this.#matches(row, out)) this.forget(id, out.uuid);
      else out.error = "Delivery could not be confirmed. Check the text and images in this thread.";
    }
  }

  // ---- What the user does ----

  #select(id: string | null) {
    // Capture the position while the old transcript is still in the document.
    if (this.current !== id) this.rememberPlace?.();
    this.current = id;
  }

  open(id: string | null) {
    this.held = id && shelf(this.threads[id]) === "you" ? id : null;
    this.fresh = id && this.threads[id].unread && this.threads[id].state !== "needs_you" ? id : null;
    this.#select(id);
    localStorage.open = id ?? "";
    if (id && !this.talks[id]) void this.#read(id);
  }

  /** The end of the open thread is on the screen, in a window the user has in front. */
  seen() {
    const t = this.thread;
    if (!t?.unread) return;
    if (this.listing) {
      this.#covered = t.id;
      return;
    }
    t.unread = false;
    void this.call("PATCH", `/api/threads/${t.id}`, { seen: true }).catch(() => {});
  }

  /** Shows the list or the chat in a narrow window. */
  show(list: boolean) {
    this.listing = list;
    // Ctrl+K asks for the list again when it already shows.
    if (list) return;
    const covered = this.#covered;
    this.#covered = null;
    if (covered && covered === this.current) this.seen();
  }

  /** Whether the user has said that agents may start in a folder, and whether it has git. Null when nobody could answer. */
  folder = (cwd: string): Promise<{ trusted: boolean; git: boolean } | null> => this.call("GET", `/api/trust?${new URLSearchParams({ cwd })}`).catch(() => null);
  trust = (cwd: string) => this.#ask("POST", "/api/trust", { cwd });

  /** Conversations the user has had in an approved folder outside Styr, latest first. */
  async earlier(cwd: string): Promise<{ conversations: Conversation[]; more: boolean }> {
    const none = { conversations: [], more: false };
    return this.canMove ? this.call("GET", `/api/conversations?${new URLSearchParams({ cwd })}`).catch(() => none) : none;
  }
  /** Makes Styr's agent let go of the conversation, and gives the commands that carry it on in a terminal. */
  terminal = (id: string): Promise<{ commands: { shell: string; command: string }[] }> => this.call("POST", `/api/threads/${id}/terminal`, {});

  /** Starts Claude Code while the user is still writing, so the answer comes sooner. */
  warm(id: string) {
    void this.call("POST", `/api/threads/${id}/warm`, {}).catch(() => {});
  }

  /** The same for a thread that does not exist yet. */
  prepare(cwd: string, model: string | null, mode: string | null) {
    void this.call("POST", "/api/prepare", { cwd, model, mode }).catch(() => {});
  }

  async create(cwd: string, text: string, images: Picture[], model: string | null, mode: string | null, copy = false, conversation: string | null = null): Promise<boolean> {
    if (this.#creating) {
      this.say("Wait for the first thread to open before starting another.");
      return false;
    }
    this.#creating = true;
    if (this.#warned) endCreation(true);
    this.#warned = false;
    try {
      const first = await beginCreation(text, images, [cwd, model, mode, copy, ...(conversation ? [conversation] : [])]);
      if (!first) {
        this.say("Could not save your message. Check other windows and available space.");
        return false;
      }
      const message = { cwd, text, images, model, mode, copy, uuid: first.uuid };
      // An older server would leave out a field it does not know and begin without the conversation. It does not have this address.
      const receipt = conversation
        ? await this.call("POST", "/api/conversations", { ...message, conversation })
        : await this.call("POST", "/api/threads", message);
      const id = receipt?.id;
      const uncertain = "Styr could not confirm delivery. Check the thread list before sending again.";
      if (typeof id !== "string" || !id.trim()) throw new Error(uncertain);
      // The thread can be there without the message, when the user has taken it back in the meantime.
      if (first.known && await this.#withdrawn(id, first.uuid)) {
        // Whoever took it back can have sent it again under another ID, also with other words. Nothing links the two.
        const left = withdrawalSnapshot(await this.call("GET", `/api/threads/${id}`));
        if (left.some(item => item.kind === "user")) {
          // The ID stays in the draft record, so the warning comes back after a reload.
          this.#warned = true;
          const title = this.threads[id]?.title;
          this.say(`This message was taken back, but ${title ? `"${title}"` : "its thread"} has messages and may include it. Nothing was sent now. Check that thread first. Sending again starts a new thread.`);
          return false;
        }
        endCreation(true);
        this.say("You already took this message back. Send it again to start a new thread.");
        return false;
      }
      const generation = this.#generation;
      await this.#read(id);
      if (!this.talks[id] && generation !== this.#generation) await this.#read(id);
      const talk = this.talks[id];
      const row = talk && await this.#confirmedRow(id, talk.items, first.uuid);
      if (!row || !await this.#matches(row, { text, images })) {
        if (this.historyIssue[id] && this.toast) throw new Error(this.toast.text + " " + uncertain);
        throw new Error(uncertain);
      }
      this.held = id;
      endCreation(true);
      const transfer = await transferNewDraft(id);
      if (transfer === "separate") this.say("Your next draft was saved separately under New thread.");
      if (transfer === "unsaved") this.say("Message sent. Check New thread and keep this window open. The draft could not be saved.");
      this.fresh = null;
      this.#select(id);
      // A reconnect may have left that read behind or dropped its history. A read that failed is not repeated.
      if (!this.talks[id]) void this.#read(id);
      try {
        localStorage.open = id;
      } catch {
        // A full store cannot turn a confirmed message back into an unsent draft.
        if (transfer === "done") this.say("Message sent. Styr could not remember the open thread.");
      }
      this.folders = [cwd, ...this.folders.filter((f) => f !== cwd)];
      return true;
    } catch (e) {
      this.say((e as Error).message);
      return false;
    } finally {
      this.#creating = false;
      endCreation();
    }
  }

  send(id: string, text: string, images: Picture[], uuid: string = crypto.randomUUID()) {
    const waiting = this.outbox[id]?.find((o) => o.uuid === uuid);
    const same = !!waiting && sameDraft(waiting, { text, images });
    // An ID belongs to one message. Other words or pictures are a new one.
    if (waiting && !same) uuid = crypto.randomUUID();
    const out: Outgoing = { uuid, text, images, error: null };
    // The caller clears the draft next, so the message must be in storage, also when it was there before.
    if (!(same && isSaved(uuid)) && !remember(id, out)) {
      this.say("Message not sent. Keep this window open and free some storage.");
      return false;
    }
    if (!same) this.outbox[id] = [...(this.outbox[id] ?? []), out];
    // Without an error it is on its way already.
    if (!same || waiting?.error) void this.deliver(id, uuid);
    return true;
  }

  async resend(id: string, uuid: string) {
    const out = this.outbox[id]?.find(o => o.uuid === uuid);
    if (!out?.takenBack || !out.error) return;
    out.error = null;
    try {
      const receipt = await this.#receipt(id, uuid);
      if (!receipt.withdrawn || "replacement" in receipt) throw new Error();
      const next = await restart(id, out);
      if (!next) throw new Error();
      this.outbox[id] = this.outbox[id].map(o => o.uuid === uuid ? next : o);
      await this.deliver(id, next.uuid);
    } catch {
      out.error = "Could not verify or save a new attempt. Check your connection, storage and other windows.";
    }
  }

  async deliver(id: string, uuid: string, closed = false) {
    const out = this.outbox[id]?.find((o) => o.uuid === uuid);
    if (!out || out.takenBack) return;
    const retry = !!out.error;
    out.error = null;
    delete this.unchecked[uuid];
    try {
      await this.call("POST", `/api/threads/${id}/send`, { uuid, text: out.text, images: out.images, ...(closed ? { closed } : {}) });
      if (this.outbox[id]?.some((m) => m.uuid === uuid)) {
        // A duplicate POST succeeds without a new socket event. Read after the receipt.
        if (this.#loading.has(id)) this.#refresh.add(id);
        else await this.#read(id);
        if (!out.takenBack && this.outbox[id]?.some((m) => m.uuid === uuid) &&
          !this.talks[id]?.items.some(i => i.kind === "user" && i.uuid === uuid)) {
          out.error = "Check the thread before trying again";
        }
      }
    } catch (e) {
      out.error = (e as Error).message;
      if (e instanceof Rejected && e.unchecked) this.unchecked[uuid] = true;
      if (retry && e instanceof Rejected) await this.#confirmedRow(id, [], uuid, out);
    }
  }

  forget(id: string, uuid: string) {
    forgetSaved(uuid, this.outbox[id]?.find(o => o.uuid === uuid)?.slot);
    this.outbox[id] = (this.outbox[id] ?? []).filter((o) => o.uuid !== uuid);
  }

  /** With `read` the agent goes on at once with the messages that wait. Without, they are given back. */
  /** Interrupt and send names the decisions the user could see, so the server denies no other. A plain stop is about them all. */
  stop = (id: string, read = false, decisions?: number[]) => this.#ask("POST", `/api/threads/${id}/stop`, { read, decisions });
  async withdraw(id: string, message: UserItem) {
    const { uuid, text } = message;
    if (this.#withdrawing.has(uuid)) return;
    this.#withdrawing.add(uuid);
    const notice = this.toast;
    try {
      // Verify receipt support before deletion. A stale row may already have a receipt.
      const withdrawn = await this.#withdrawn(id, uuid).catch(() => null);
      if (withdrawn === null) {
        this.say("Could not check the message. Reconnect or update the server before taking it back.");
        return;
      }
      if (withdrawn) {
        if (!await settleWithdrawal(id, uuid, true)) this.say("Check other windows and available space, then reopen Styr to restore the saved message.");
        await this.#read(id);
        return;
      }
      const images = await Promise.all(message.images.map(i => this.pictureData(i))).catch(() => null);
      if (!images || !await prepareWithdrawal(id, { uuid, text, images })) {
        this.say("Could not save a copy. The message is still in the thread.");
        return;
      }
      try {
        await this.call("POST", `/api/threads/${id}/withdraw`, { uuid });
      } catch (e) {
        this.say((e as Error).message);
        if (e instanceof Rejected) {
          const removed = await this.#withdrawn(id, uuid).catch(() => null);
          if (removed !== null && !await settleWithdrawal(id, uuid, removed)) this.say("Check your saved draft after reopening Styr.");
        }
        this.#withdrawing.delete(uuid);
        if (this.#loading.has(id)) this.#refresh.add(id);
        else void this.#read(id);
        return;
      }
      if (!await settleWithdrawal(id, uuid, true)) this.say("Check other windows and available space, then reopen Styr to restore the saved message.");
    } finally {
      this.#withdrawing.delete(uuid);
    }
    if (notice?.archiveQueue?.thread === id && this.toast === notice) {
      // Several HTTP confirmations can arrive before their WebSocket removals.
      const { withdrawn } = notice.archiveQueue;
      withdrawn.push(uuid);
      const items = this.talks[id]?.items;
      const waiting = items?.some((i) =>
        i.kind === "user" && (i.status === "sending" || i.status === "queued") && !withdrawn.includes(i.uuid)
      );
      if (waiting === false) this.toast = null;
    }
    return true;
  }
  /** Continue when the usage limit opens, or no longer. `at` is the time the user saw. */
  waitForLimit = (id: string, wait: boolean, at: number | null) => this.#ask("POST", `/api/threads/${id}/limit`, { wait, at });
  async again(id: string, uuid: string, confirmUncertain = false, closed = false) {
    delete this.unchecked[uuid];
    try {
      await this.call("POST", `/api/threads/${id}/again`, { uuid, ...(confirmUncertain ? { confirm_uncertain: true } : {}), ...(closed ? { closed } : {}) });
      return true;
    } catch (e) {
      if (e instanceof Rejected && e.unchecked) this.unchecked[uuid] = true;
      this.say((e as Error).message);
      return false;
    }
  }
  answer(id: string, body: { request: string; choice: string; message?: string; answers?: Record<string, string> }) {
    if (!this.decisionIds || !this.historyReady(id) || !this.talks[id].items.some(i => i.kind === "ask" && i.status === "open" && i.request === body.request)) {
      return Promise.resolve(false);
    }
    // A server downgraded after the last state read must not accept an unbound decision.
    return this.#ask("POST", `/api/threads/${id}/v1/answer`, body);
  }
  change = (id: string, patch: Json) => this.#ask("PATCH", `/api/threads/${id}`, patch, patch.archived === true ? id : undefined);

  async finish(id: string) {
    if (!(await this.change(id, { archived: true }))) return;
    if (this.current === id) this.open(null);
    this.say(`"${this.threads[id].title}" archived`, async () => {
      if (await this.change(id, { archived: false })) this.open(id);
    });
  }

  /** Threads that wait for the user, in the order the list shows them. */
  waiting = () => this.list.filter((t) => shelf(t) === "you" || t.id === this.held).sort(byNeed);

  /** The next one after the open one, round and round. */
  nextWaiting() {
    const all = this.waiting();
    const at = all.findIndex((t) => t.id === this.current);
    const next = all[(at + 1) % all.length];
    if (next && next.id !== this.current) this.open(next.id);
    else this.say("No other threads need you");
  }

  say(text: string, undo?: () => void, archiveId?: string) {
    clearTimeout(this.#toastTimer);
    this.toast = { text, undo, archiveQueue: archiveId ? { thread: archiveId, withdrawn: [] } : undefined };
    this.#toastTimer = window.setTimeout(() => (this.toast = null), 7000);
  }
}

const openQuestions = (items: Item[]) =>
  items.filter((i): i is AskItem => i.kind === "ask" && i.what === "question" && i.status === "open").map((i) => i.request);

export const styr = new Styr();
