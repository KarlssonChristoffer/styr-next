import type { SpeechSource } from "./speech";

/** How this build hears speech. While it does not work there is no button and no key. See docs/DICTATION.md. */
export const source: SpeechSource = {
  works: false,
  start() {
    throw Error("There is nothing to listen with");
  },
};
