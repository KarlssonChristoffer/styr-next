# Dictation
<!-- för: Christoffer -->
<!-- covers: app/src/lib/speech.ts, app/src/lib/speechSource.ts, app/src/lib/dictation.svelte.ts, app/src/lib/spoken.ts, app/src/lib/dictate.svelte.ts, app/src/parts/MicrophoneSign.svelte, app/src/parts/Microphone.svelte, app/src/lib/localSpeech.svelte.ts, app/src/lib/phrases.ts, app/src/parts/DictationSetup.svelte, server/src/dictation.rs, server/src/dictation/tests.rs, server/src/sha256.rs, server/tests/dictation.rs, tests/dictation.test.cjs, tests/pretend-speech.ts -->

You can speak in the message box. The words come from a program on your own computer, whisper.cpp with the National Library of
Sweden's small model. A second, tiny model, Silero, tells speech from other sounds. It is tried on Linux with public Swedish speech. It has not been tried on Windows yet, see [below](#only-a-windows-pc-can-show).

## The choice

You chose **Local** on 24 December 2026, and later the same day the speech detector. That is a yes to downloading the program and the two models once, to Styr running that program,
and to the microphone. It is not a yes to any other program, to a cost, or to installing anything without you.

## Get it, use it, remove it

1. Open the page for a new thread. Under the message box is a button: "Download dictation, 184 MB from github.com and huggingface.co".
   Nothing is downloaded before you press it, and you can cancel.
2. When it is done, a microphone button shows in every message box. Press Ctrl+D, or hold it, and speak. Your words come phrase by
   phrase, a few seconds after each pause. Change them as you like. Nothing is sent before you press Enter yourself.
3. "Remove dictation" on the same page takes all of it away again. After a download that failed it is called "Remove what is left of it".

The files are in the folder `dictation` in Styr's data folder. The installer is not bigger than before.

## The four ways

Read on 24 December 2026, before the choice. The figures are other people's. What was measured here is under [Speed](#speed).

| | Win+H in Windows | Speech recognition in WebView2 | Windows' speech interface from the shell | whisper.cpp on the computer |
|---|---|---|---|---|
| Swedish mixed with English | Swedish is supported [1]. You choose one language at a time, through the keyboard language [1]. How well it takes English words inside Swedish is not stated | One language is set per recording [2]. Mixing is not stated | Only languages the computer reports as installed [3] | KBLab reports 7.3 % word errors for its small model on one Swedish test, against 20.6 % for OpenAI's model of the same size [4]. That is the full model. The compressed one that Styr downloads has no published figure. The old program noted that English words come out as spoken, but there is no figure for mixed speech |
| What leaves the computer | The sound, to Microsoft [1][5]. Microsoft says it is not stored without your permission [5] | The sound, to Microsoft's servers [6] | The sound, for free dictation [7] | Nothing after the download |
| Cost | None | None | None | None |
| Installer | Unchanged | Unchanged | Styr would need another kind of package, see below | Unchanged. 8 MB program and 175 MB model on first use [8], and 0.9 MB for the speech detector. The medium model is 539 MB and the large 1081 MB |
| Speed | Follows the internet connection. Not measured | Follows the internet connection. Not measured | Follows the internet connection. Not measured | Seconds per phrase without a graphics card. Two reports for OpenAI's small model measure different things and cannot be compared: 1.4 to 4.8 s for one step only, the encoder, in 2022 [9], and 3.5 to 15.3 s for a whole 11 s recording on a fast laptop, with starting the program and loading the model. That laptop took 1.1 s with its Nvidia card [10] |
| Licence | Part of Windows | Part of WebView2 | Part of Windows | MIT for the program [11] and the speech detector [13], Apache 2.0 for the model [4] |
| Mac and Linux | No. Both have to rely on their own system's dictation | No. It is a different web engine there | No | The program runs on both [11]. Microphone access in Styr's window has to be tried on each |
| Risk of breaking | Low for the text itself. Microsoft can change the commands at any time | High. A developer reports that it stopped working in WebView2 153. Microsoft could not repeat the fault, and the report is still open [6] | High. Microsoft lists it as needing a packaged app [12] | Low. The version is pinned and does not update itself. Styr has to look after a program and a download |

### Why not the others

**Win+H** needs nothing new and writes in the message box today. Two things speak against it as the only way. The sound goes to
Microsoft. It also has spoken commands: "tryck på retur" presses Enter [1]. To Styr that may look exactly like your own key, so
speech could then send a message or answer a question. That must never happen.

**WebView2** has the function, but a developer reports that it gives an error since version 153. Microsoft's engineer wrote that they
could not repeat it. The report is still open, and the workaround in it is an internal switch [6]. It was not tried here.

**Windows' speech interface** is on Microsoft's list of functions that need package identity [12]. Styr's installer does not give
it one. For free dictation it also uses a remote service [7].

## Your voice

Sound is never written to disk or to a log, and never leaves the computer. It is held in three places, all in memory:

| Where | What | How long |
|---|---|---|
| Styr's window | The phrase you are speaking, at most 25 seconds. When nobody speaks, the last third of a second | Until the phrase has been sent to Styr's server on the same computer and its words are back. Phrases wait here if the program is behind |
| Styr's server | One phrase, or a few if several windows wait | Until it has been handed to the program through a pipe |
| whisper.cpp | One phrase | Until its words are ready. Then the program ends |

The memory is given back but not wiped, and like any memory it can end up in the system's swap file or in a crash report made by the system.
The words are ordinary text. They are saved in the draft as if you had typed them.

## The program and its files

- Each file is one exact version, fetched over HTTPS with the system's own `curl` and unpacked with its own `tar`. Its size and
  SHA-256 are in `server/src/dictation.rs`. The publishers show these sums themselves: GitHub on the release page and Hugging Face on
  each file's page. One more sum is Styr's own, over the unpacked files, worked out from the archive with the published sum.
- A file that is cut short, broken or changed is removed and never run. The program's files are checked before every phrase, since
  whisper.cpp loads any library with the right name from its folder. The models are read through once for each time the server starts,
  and again if a size or date changes.
- The program is started directly, without a shell, with arguments that are fixed apart from the number of threads and the phrase's
  length. It gets no settings from your environment, opens no port and uses half of the processor's threads, on Windows at low priority.
- One program runs for each phrase, and one at a time. It is ended when you press Esc, when the window closes and when the server
  stops. If the server is killed on Linux, the program finishes its phrase and then ends by itself.
- `STYR_WHISPER` points out a program of your own instead, for tests.

There is a program ready to run for Windows and Linux on ordinary 64-bit Intel and AMD processors. whisper.cpp has none for the
Mac, so no button shows there.

## Sounds that are not speech

The model writes words for almost any sound. Silence, a key press and a hum all came out as "Tack.". Three things stop that:

- A sound that is over within a tenth of a second is not sent to the program.
- The speech detector looks at the phrase before the model does. Of 24 public recordings of typing, mouse clicks, knocks and breathing
  three still became a word, all of them "Ja" or "Tack". 18 recordings of a short English word all came through.
- An answer without a letter or a digit counts as nothing.

So a stray "Tack." can still land in the message box, though seldom. Nothing is sent by it. A whisper or a word far from the microphone
may be taken for noise. That has not been measured.

## Speed

Measured on 24 December 2026 on a Linux server with four processor threads at 2.8 GHz and no graphics card, of which Styr used two.
The sound is from the public FLEURS test. The times include starting the program and loading the model.

| Speech | Time until the words came |
|---|---:|
| 3.6 s | 3.2 s |
| 11.7 s | 8.3 s |
| 17.8 s | 8.7 s |

These are single runs without the speech detector, which adds a few tenths of a second when the computer is idle. With it, eight
clips of 6 to 14 s took 5 to 10 s, and 11 of their 167 words were wrong.

When agents keep every processor thread busy, a phrase of 6 s took 9 s. The detector takes four threads whatever it is told, so the
program's threads are made to sleep while they wait. Without that the same phrase had not come after 22 s. This was measured on Linux
only, and Windows has another library for it.

Three clips say nothing certain about how many words are wrong. The longer two came out readable, with
two unusual names misheard. Your computer is probably faster, but that has to be measured there. No graphics card is used.

### Compare the models in ten minutes

Nobody has published how well any model takes Swedish mixed with English. The choice is one line, `MODEL` in `server/src/dictation.rs`,
and it can be tried without building anything. Each model gets a Styr of its own, apart from your real one. The downloads are
184, 548 and 583 MB, so start them before the ten minutes.

Run this in PowerShell, with the path to your `Styr.exe` in the first line:

```powershell
$styr = "C:\path\to\Styr.exe"
$port = 7990
foreach ($model in "small", "medium", "turbo") {
  $env:STYR_HOME = "$env:TEMP\styr-dictation-$model"; $env:STYR_PORT = $port++; $env:STYR_DICTATION_MODEL = $model
  Start-Process $styr
  Read-Host "This is $model. Press Enter here for the next one"
}
```

`small` and `medium` are KB-Whisper. `turbo` is OpenAI's large-v3-turbo.

1. Choose a scratch folder in each window, press Download, and wait until all three have a microphone button. Send nothing.
2. Say the same six sentences in each, for example "Byt namn på checkout-komponenten", "Kör testerna i pull requesten",
   "Varför failar bygget på main?", "Lägg till en retry med backoff i API-klienten", "Mergea inte innan CI är grön" and one of your own.
3. Note for each: wrong Swedish words, wrong English words, and the seconds from the end of the sentence to its words.
4. Take the smallest one whose mistakes you would not have to correct. Longer waits are felt in every sentence.

Close the windows. Then stop each server and delete its folder:

```powershell
foreach ($model in "small", "medium", "turbo") {
  $env:STYR_HOME = "$env:TEMP\styr-dictation-$model"
  Start-Process -Wait $styr "--quit"
  Remove-Item -Recurse "$env:TEMP\styr-dictation-$model"
}
Remove-Item Env:STYR_HOME, Env:STYR_PORT, Env:STYR_DICTATION_MODEL
```

## What is built

Once the files are there the message box has a microphone button, and Ctrl+D (or Cmd+D on a Mac) does the same:

- A short press turns the microphone on, and the next one turns it off. Held down, it is on for as long as you hold it.
- A red dot and "Microphone on" show from the moment sound really comes.
- A finished phrase goes in at the cursor. Nothing you had written is changed, and undo takes back only the spoken words.
- Enter while speaking turns the microphone off, wherever the cursor is. It does not send or answer, and neither does an Enter or Esc within 0.4 s after dictation ended. Sending is held back until the last words are in the box.
- Esc turns the microphone off and drops what has not become words yet. It does not stop the agent.
- Speech never presses anything. A question that appears meanwhile stays open until you answer it yourself.
- Words go in only when the cursor is in the message box or nowhere. If you are on a button, in another field or have selected text in
  the conversation, they wait, and the message cannot be sent before they are in.
- If you switch threads, the microphone closes and the last words go to the thread you said them in. That thread's message is held
  back until they have come, also if you leave and come back.
- If you speak while your first message is still opening its thread, the words follow the text you had begun into that thread.
  If you open the thread from the list before that, both stay under New thread, and Styr says so.
- If you close the window, the microphone closes and the words you could read are saved in their drafts. What you had said but could not
  read yet is lost.
- Only one Styr window listens at a time, and the next one waits until the first has closed its microphone. Minimizing the window or covering the chat with the list also turns it off.
- If the window itself freezes for about a second while you speak, what you said then is lost without a word about it. Shorter stops lose next to nothing.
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

Then repeat 1 to 6 with Ctrl+D, and go through the list below.

### Only a Windows PC can show

The Windows code compiles and its files and sums were checked, but none of it has run there.

- **That the program starts.** The Windows build of whisper.cpp needs Microsoft's Visual C++ Redistributable (x64), which is not in the
  download. Many computers already have it. If it is missing, Styr says so before it fetches the model, and keeps nothing. Styr does not
  install it, since you have not said yes to that.
- That Windows' own `curl` and `tar` fetch and unpack the files, and that the virus protection lets the program run.
- Windows' question about the microphone in Styr's window, what happens when you say no, and whether it asks again every time.
- Pulling out the microphone while speaking, and that its symbol in the taskbar goes away at once on every way of stopping.
- **How long a phrase takes while agents work.** Let one compile something and dictate. If the words take much longer than on an idle
  computer, the setting that makes waiting threads sleep does not work there.
- That it works when your user name has letters such as å, ä or ö. whisper.cpp for Windows cannot open such a path, so Styr gives it
  the files by a short path from its own folder.
- That no black window blinks for each phrase, that the program ends when the window closes and when Styr stops, and that nothing else slows down.
- How your microphone and room suit the way pauses are found. If words are missing or sentences are cut, that is the first thing to look at.
- The time from the end of a phrase to its words, and which model is best.

## Sources

1. [Microsoft: voice typing, its languages and its commands](https://support.microsoft.com/en-us/windows/use-voice-typing-to-talk-instead-of-type-on-your-pc-fec94565-c4bd-329d-e59a-af033fa5689f)
2. [MDN: SpeechRecognition](https://developer.mozilla.org/en-US/docs/Web/API/SpeechRecognition)
3. [Microsoft: choose the language of the speech recognizer](https://learn.microsoft.com/en-us/windows/apps/design/input/specify-the-speech-recognizer-language)
4. [KBLab: kb-whisper-small, results and licence](https://huggingface.co/KBLab/kb-whisper-small). The figures are KBLab's own, for the FLEURS test
5. [Microsoft: speech and privacy](https://support.microsoft.com/en-us/help/4468250/)
6. [WebView2 issue 5724, one developer's report that Microsoft could not repeat](https://github.com/MicrosoftEdge/WebView2Feedback/issues/5724)
7. [Microsoft: speech interactions](https://learn.microsoft.com/en-us/windows/apps/design/input/speech-interactions)
8. File sizes from [KBLab's files](https://huggingface.co/KBLab/kb-whisper-small/tree/main) and the [whisper.cpp 1.9.2 download](https://sourceforge.net/projects/whisper-cpp.mirror/files/v1.9.2/) the old program used
9. [whisper.cpp issue 89, reported by users](https://github.com/ggml-org/whisper.cpp/issues/89). The encoder step only, mostly from 2022, on a Ryzen 9 5950X, a Ryzen 9 3900X and an i7-11800H
10. [StarWhisper's measurements](https://starwhisper.ai/whisper-benchmark.html). From a company that sells a dictation program, on an i9-13980HX with an RTX 4090. The range covers several programs and settings
11. [whisper.cpp](https://github.com/ggml-org/whisper.cpp)
12. [Microsoft: Windows functions in desktop programs](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-supported-api)
13. [Silero VAD for whisper.cpp](https://huggingface.co/ggml-org/whisper-vad)

The old program: [voice.ts](https://github.com/KarlssonChristoffer/styr/blob/main/app/src/lib/voice.ts), [voice.rs](https://github.com/KarlssonChristoffer/styr/blob/main/crates/hub-core/src/voice.rs) and [voice_config.rs](https://github.com/KarlssonChristoffer/styr/blob/main/crates/hub-core/src/voice_config.rs).
