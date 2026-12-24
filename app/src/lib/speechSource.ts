import { local } from "./localSpeech.svelte";
import type { SpeechSource } from "./speech";

/** How this build hears speech. While it does not work there is no button and no key. See docs/DICTATION.md. */
export const source: SpeechSource = local;
