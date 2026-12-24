import { Phrases, PIECE, RATE } from "./phrases";
import type { Hearing, Recording, SpeechSource } from "./speech";
import { styr } from "./styr.svelte";

/** What the server says about the program and the model. */
export interface Status {
  state: "unsupported" | "absent" | "fetching" | "ready";
  /** Bytes, and the addresses they come from. Missing when the server has a program of its own. */
  size?: number;
  from?: string[];
  got?: number;
  /** Something from an earlier download is on the disk. */
  left?: boolean;
  error?: string;
}

/**
 * Speech to words on this computer. The microphone's sound stays in memory here until its phrase is sent to Styr's own server,
 * which answers with the words. See docs/DICTATION.md.
 */
class LocalSpeech implements SpeechSource {
  status = $state.raw<Status>({ state: "unsupported" });
  #timer = 0;

  get works() {
    return this.status.state === "ready";
  }

  /** Asks the server, and again while a download is going on. */
  async look() {
    clearTimeout(this.#timer);
    try {
      this.status = await styr.call("GET", "/api/dictation");
    } catch {
      // An older server, or none right now. The next connection asks again.
      return;
    }
    if (this.status.state === "fetching") {
      clearTimeout(this.#timer);
      this.#timer = window.setTimeout(() => this.look(), 500);
    }
  }

  /** Only from a button that says what is downloaded. */
  install = () => this.#change("install");
  /** Also stops a download. */
  remove = () => this.#change("remove");
  async #change(what: string) {
    try {
      await styr.call("POST", `/api/dictation/${what}`, {});
    } catch (e) {
      styr.say((e as Error).message);
    }
    await this.look();
  }

  start(on: Hearing): Recording {
    const phrases = new Phrases();
    const asked = new AbortController();
    const { signal } = asked;
    let stream: MediaStream | undefined;
    let context: AudioContext | undefined;
    let closed = false;
    /** One phrase at a time, so the words come in the order they were said. */
    let last: Promise<void> = Promise.resolve();

    const close = () => {
      closed = true;
      for (const track of stream?.getTracks() ?? []) track.stop();
      void context?.close();
      stream = context = undefined;
    };
    const cancel = () => {
      close();
      asked.abort();
    };
    const send = (sound: Int16Array<ArrayBuffer> | undefined) => {
      if (!sound) return;
      last = last.then(async () => {
        if (signal.aborted) return;
        const { words } = await styr.call("POST", "/api/dictation/words", sound, signal);
        if (!signal.aborted) on.words(words);
      });
      last.catch(() => {
        if (signal.aborted) return;
        cancel();
        on.fail("failed");
        // It may be gone or changed, and then the button goes too.
        void this.look();
      });
    };
    const finish = (then: () => void) => {
      if (closed) return;
      close();
      send(phrases.end());
      last.then(() => signal.aborted || then(), () => {});
    };

    void (async () => {
      try {
        const got = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 } });
        // Closed while the system was asking.
        if (closed) return got.getTracks().forEach((track) => track.stop());
        stream = got;
        got.getAudioTracks()[0].onended = () => {
          finish(() => on.fail("no-microphone"));
          on.closed();
        };
        context = new AudioContext({ sampleRate: RATE });
        const pieces = context.createScriptProcessor(PIECE, 1, 1);
        let heard = false;
        pieces.onaudioprocess = (e) => {
          if (closed) return;
          if (!heard) on.listening();
          heard = true;
          send(phrases.add(e.inputBuffer.getChannelData(0)));
        };
        context.createMediaStreamSource(got).connect(pieces);
        // It only runs when it leads somewhere. Nothing is written to its output, so nothing is heard.
        pieces.connect(context.destination);
      } catch (e) {
        if (signal.aborted) return;
        cancel();
        const name = (e as Error).name;
        on.fail(name === "NotAllowedError" ? "refused" : name === "NotFoundError" || name === "NotReadableError" ? "no-microphone" : "failed");
      }
    })();
    return { stop: () => finish(() => on.done()), cancel };
  }
}

export const local = new LocalSpeech();
