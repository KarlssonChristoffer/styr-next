// A made-up speech source, only for tests/dictation.test.cjs, which builds a window of its own with it.
// It never opens a microphone. The test says what is "heard" through `window.speech`.
import type { Hearing, SpeechSource } from "../app/src/lib/speech";

const speech = { log: [] as string[], on: undefined as Hearing | undefined, open: false };
Object.assign(window, { speech });

export const source: SpeechSource = {
  works: true,
  start(on) {
    speech.log.push("start");
    speech.on = on;
    speech.open = true;
    const close = (how: string) => () => {
      speech.log.push(how);
      speech.open = false;
    };
    return { stop: close("stop"), cancel: close("cancel") };
  },
};
