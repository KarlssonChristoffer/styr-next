# Dictation
<!-- för: Christoffer -->
<!-- covers: app/src/lib/speech.ts, app/src/lib/speechSource.ts, app/src/lib/dictation.svelte.ts, app/src/lib/spoken.ts, app/src/lib/dictate.svelte.ts, app/src/parts/MicrophoneSign.svelte, app/src/parts/Microphone.svelte, tests/dictation.test.cjs, tests/pretend-speech.ts -->

The message box is ready for speech, but nothing in Styr can hear yet. There is no button until you have chosen how.

## The choice

**Recommendation: a local program, whisper.cpp with the National Library of Sweden's small model.** It is the way your old
program worked. The sound stays on the computer, Swedish is what the model was trained for, and no spoken command can press Enter.

Answer with one word:

- **Local** means yes to three things: whisper.cpp for Windows (8 MB) and the Swedish model (175 MB) are downloaded once,
  after you press a button that says so; Styr runs that program while you dictate; and the window may use the microphone.
  The installer stays the size it is.
- **Windows** means that you use Win+H, and that Styr gets no button of its own. Nothing is built or downloaded.

Until you answer you can try Win+H in the message box. Do not say "tryck på retur": it presses Enter, which can send the message.

## The four ways

Read on 24 December 2026. Nothing here was measured with real speech.

| | Win+H in Windows | Speech recognition in WebView2 | Windows' speech interface from the shell | whisper.cpp on the computer |
|---|---|---|---|---|
| Swedish mixed with English | Swedish is supported [1]. You choose one language at a time, through the keyboard language [1]. How well it takes English words inside Swedish is not stated | One language is set per recording [2]. Mixing is not stated | Only languages the computer reports as installed [3] | The Swedish model has 7.3 % word errors on one Swedish test, against 20.6 % for OpenAI's model of the same size [4]. The old program noted that English words come out as spoken, but there is no figure for mixed speech |
| What leaves the computer | The sound, to Microsoft [1][5]. Microsoft says it is not stored without your permission [5] | The sound, to Microsoft's servers [6] | The sound, for free dictation [7] | Nothing after the download |
| Cost | None | None | None | None |
| Installer | Unchanged | Unchanged | Styr would need another kind of package, see below | Unchanged. 8 MB program and 175 MB model on first use [8]. The medium model is 539 MB and the large 1081 MB |
| Speed | Follows the internet connection. Not measured | Follows the internet connection. Not measured | Follows the internet connection. Not measured | Seconds per phrase without a graphics card. Reports for the ordinary small model: 1.4 to 4.8 s for the heaviest step on three processors [9], and 3.5 to 15.3 s for an 11 s recording on a fast laptop, including start. The same laptop took 1.1 s with its Nvidia card [10] |
| Licence | Part of Windows | Part of WebView2 | Part of Windows | MIT for the program [11], Apache 2.0 for the model [4] |
| Mac and Linux | No. Both have to rely on their own system's dictation | No. It is a different web engine there | No | The program runs on both [11]. Microphone access in Styr's window has to be tried on each |
| Risk of breaking | Low for the text itself. Microsoft can change the commands at any time | High. It stopped working in WebView2 153, and the report is still open [6] | High. Microsoft lists it as needing a packaged app [12] | Low. The version is pinned and does not update itself. Styr has to look after a program and a download |

### Why not the others

**Win+H** needs nothing new and writes in the message box today. Two things speak against it as the only way. The sound goes to
Microsoft. It also has spoken commands: "tryck på retur" presses Enter [1]. To Styr that may look exactly like your own key, so
speech could then send a message or answer a question. That must never happen.

**WebView2** has the function, but Microsoft's service answers it with an error since version 153. The workaround is an internal
switch that Microsoft can remove [6].

**Windows' speech interface** is on Microsoft's list of functions that need package identity [12]. Styr's installer does not give
it one. For free dictation it also uses a remote service [7].

### What Local still needs

- Sound must go to whisper.cpp in memory. The old program wrote a WAV file for each phrase. The new one must not.
- The downloaded files need a pinned version and a checksum, and a failed download must be safe to try again.
- The language is set to Swedish. The old program found that automatic detection took short Swedish phrases for English or Norwegian.
- A graphics card makes a clear difference. Start with the small model on the processor, and measure on the real computer before adding more.
- `app/src/lib/speechSource.ts` is the only place in the window that has to change to turn it on.

## What is built

With a speech source in place the message box has a microphone button, and Ctrl+D (or Cmd+D on a Mac) does the same:

- A short press turns the microphone on, and the next one turns it off. Held down, it is on for as long as you hold it.
- A red dot and "Microphone on" show from the moment it is really open. The phrase being spoken shows beside it.
- A finished phrase goes in at the cursor. Nothing you had written is changed, and undo takes back only the spoken words.
- Enter while speaking turns the microphone off. It does not send. Sending is held back until the last words are in the box.
- Esc turns the microphone off and drops the unfinished words. It does not stop the agent.
- Speech never presses anything. A question that appears meanwhile stays open until you answer it yourself.
- If you switch threads, the microphone closes and the last words go to the thread you said them in.
- If you close the window, the microphone closes and the words you could read are saved in the draft. If you had just left another
  thread, words still on their way to that one are lost.
- Only one Styr window listens at a time. Minimizing the window or covering the chat with the list also turns it off.
- If the microphone is missing or refused, or if dictation fails, Styr says so. The words in the box stay.

## Win+H and the message box

The code and a browser test show that nothing in Styr stops text that comes without key presses. It goes in at the cursor, a phrase
that is rewritten while you speak ends up once, a new line does not send, undo works, and the draft is saved. With a question open,
the same text stays in the box and answers nothing.

Two limits remain. The message box must have the cursor when you start, since text without key presses goes nowhere else.
And a spoken Enter counts as Enter, as described above.

## Test on the real PC

Use a scratch project and a thread where nothing important can happen. About ten minutes.

1. Click in the message box and press Win+H. Say "Byt namn på checkout-komponenten och kör testerna i pull requesten". Check the words, and that nothing was sent.
2. Put the cursor in the middle of a sentence and dictate two words. The rest must be unchanged. Press Ctrl+Z.
3. Ask the agent to run a command so that a permission question opens. Dictate "ja" and "ett". The question must stay open.
4. With the question still open, empty the box and say "tryck på retur". Note what happens. Then write a draft and say it again. Expect it to be sent.
5. Click in the conversation, so that the box has no cursor, and start Win+H. Note where the words go.
6. Dictate ten sentences you would really say. Count the wrong words, and the English ones apart. This is what Local has to beat.

When Local is built, repeat 1 to 6 with Ctrl+D and also check: Windows' question about the microphone, saying no to it, pulling out
the microphone while speaking, the microphone symbol in the taskbar going away at once on every way of stopping, and the
time from the end of a phrase to its words.

## Sources

1. [Microsoft: voice typing, its languages and its commands](https://support.microsoft.com/en-us/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f)
2. [MDN: SpeechRecognition](https://developer.mozilla.org/en-US/docs/Web/API/SpeechRecognition)
3. [Microsoft: choose the language of the speech recognizer](https://learn.microsoft.com/en-us/windows/apps/design/input/specify-the-speech-recognizer-language)
4. [KBLab: kb-whisper-small, results and licence](https://huggingface.co/KBLab/kb-whisper-small). The figures are KBLab's own, for the FLEURS test
5. [Microsoft: speech and privacy](https://support.microsoft.com/en-us/help/4468250/)
6. [WebView2 issue 5724, open since version 153](https://github.com/MicrosoftEdge/WebView2Feedback/issues/5724)
7. [Microsoft: speech interactions](https://learn.microsoft.com/en-us/windows/apps/design/input/speech-interactions)
8. File sizes from [KBLab's files](https://huggingface.co/KBLab/kb-whisper-small/tree/main) and the [whisper.cpp 1.9.2 download](https://sourceforge.net/projects/whisper-cpp.mirror/files/v1.9.2/) the old program used
9. [whisper.cpp issue 89, reported by users](https://github.com/ggml-org/whisper.cpp/issues/89). Mostly from 2022, on a Ryzen 9 5950X, a Ryzen 9 3900X and an i7-11800H
10. [StarWhisper's measurements](https://starwhisper.ai/whisper-benchmark.html). From a company that sells a dictation program, on an i9-13980HX with an RTX 4090
11. [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
12. [Microsoft: Windows functions in desktop programs](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-supported-api)

The old program: [voice.ts](https://github.com/KarlssonChristoffer/styr/blob/main/app/src/lib/voice.ts), [voice.rs](https://github.com/KarlssonChristoffer/styr/blob/main/crates/hub-core/src/voice.rs) and [voice_config.rs](https://github.com/KarlssonChristoffer/styr/blob/main/crates/hub-core/src/voice_config.rs).
