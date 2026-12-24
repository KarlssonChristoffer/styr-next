# Operations and security
<!-- för: Christoffer -->
<!-- covers: server/src/main.rs, server/src/ssh.rs, server/src/api.rs, shell/src/main.rs, shell/installer.nsh, app/src/lib/outbox.ts, app/src/lib/earlier.svelte.ts, .github/workflows/styr.yml -->
<a name="drift-och-säkerhet"></a>

<a name="var-arbetet-körs"></a>

## Where to run a task

| Location | How to use it |
|---|---|
| PC | Run local Windows tasks here. Choose a folder with the right agent rules. Styr uses your local Claude Code sign-in. |
| workshop | For workspace projects, enter a path such as `ssh://workshop/home/dev/projects/project`. Confirm that the folder exists and [check how Styr finds Claude Code](STYR-SSH.md#kontrollera-startvägen-i-workshop). |
| tincan | Use workshop for Styr tasks. The host itself requires a special startup script. Styr runs `claude` directly on the remote machine, so do not select tincan as the target. |
| Countersign | The agent submits an admin task and an explanation through handover. Review it in review with a separate admin account. Approval in Styr applies only to the agent’s question. |

Over SSH, Styr looks for `claude` in `~/.local/bin` first, then in the existing `PATH`. On this PC it looks on `PATH` first, then in `~/.local/bin`. In workshop, `claude --version` worked with Styr’s search path even though a plain SSH session could not find the command. Never point Styr at a versioned file in the app cache. Use the [remote test](STYR-SSH.md#prova) to check that the agent can work and resume after a restart.

<a name="vad-som-kan-läsas"></a>

## Who can read your data

The server listens on 127.0.0.1, normally on port 7979. The health check shows the version. The API and WebSocket both require the local key. Keep the key, development links containing it and full error logs private. Other processes running under your account can read your files.

Styr stores history and images locally in SQLite. The window may also store drafts and messages awaiting confirmation. Keep secrets out of both places. SSH sends text and attachments to the selected machine. Check the machine and folder in the header before sending anything private.

If the connection drops during your first message, Styr restores the message. Send it again unchanged, with the same folder and settings, and Styr opens the thread if it was already created. If you change anything or empty the message box, check whether the thread already exists before sending. You may need to attach the files again. In an existing thread, **Try again** uses the same message ID. If you see a storage warning, keep the window open until Styr confirms receipt.

<a name="återställning"></a>

## Back up and restore

1. **Stop the correct server.** Let active tasks finish. Close the window for the version you want to back up, then run that version’s executable with `--quit`. Confirm that its server has stopped before copying any files. An open window can restart the server.
   If you set `STYR_HOME`, use the exact same data folder for `--quit`. This stops only that folder’s server. Never run `--quit` without `STYR_HOME` for a separate test copy. You could stop your regular Styr server.
   In PowerShell, use `(Start-Process .\styr.exe --quit -Wait -PassThru).ExitCode`. It waits up to about 20 seconds. 0 means nothing holds the data folder’s lock. Any other number means the server may still be running, so don’t copy or replace files. Wait and try again. Builds from before this check can show 0 too early. Always confirm that `styrd` has stopped.
   The installer and uninstaller run the same step. If they can’t confirm that the server has stopped, they ask whether to try again. With `/S` or `/P` they stop without asking. If you chose to uninstall the previous version first, its uninstaller may already have removed some program files. If the message returns after you restart the computer, the installed `styr.exe` may be damaged. Check in Task Manager that `styrd.exe` isn’t running, rename `styr.exe` in the installation folder and run the installer again. Renaming the program does not move your data folder.
2. **Back up the entire data folder.** Copy `%USERPROFILE%\.styr` or the folder specified by `STYR_HOME` to private storage with the same access restrictions. Keep the SQLite files together. The backup contains a local key. It excludes window drafts and files on the remote machine.
3. **Keep the previous installer.** If the upgrade fails, stop the server and save the new data folder separately. Test the previous version with a copy of the backup in an isolated environment before switching back. Compare the last message and its images. Recovery on your PC still needs to be verified.

## If Styr does not start, or something is missing

When Styr refuses to start it says why and has not removed any of your messages. At most it has marked work that was cut off as interrupted, as the next start would. Copy the whole data folder before you try anything.

- **The database is empty or missing, but Styr has been used here.** Put `styr.db` back from a backup, together with the `styr.db-wal` of the same backup if it has one. Do not mix files from different copies. To start over without your threads, move every file out of the folder.
- **One thread cannot be read.** The others work as usual. The damaged thread stays in the list and cannot be opened. Styr never changes it, so a backup can still bring it back.
- **Styr had lost its key.** It has made a new one, and your threads are the same. Drafts and unsent messages come back in their threads. Those Styr cannot place are under **New thread**. An empty file named `key-replaced` stays in the data folder. Leave it there, since drafts in another browser may still need it.
- **The window and the server have different versions.** The list says so. Close the window, stop the server with `--quit` and start Styr again.

## Upgrading to 0.4.0

Drafts and unsent messages from 0.2.0 and 0.3.0 come back the first time the window opens. If a thread already has a newer draft, both are shown. Check the thread before you send an old message again, because it may have arrived.

The first start also removes what Claude Code wrote about its own errors in old threads, since that can hold keys. The threads then say that it was removed. This cannot be undone, so take the backup first.

Going back: finish or stop every task first. A thread that was interrupted while Claude Code made its **Separate copy** cannot go on in an earlier version. It says that a folder ending in `.unfinished` was not found, and its messages are kept. The other threads work. Use a new thread for that work. Drafts that have moved are not visible in the older window.

<a name="vad-som-granskar-en-ändring"></a>

## How changes are checked

GitHub Actions tests the window and server, audits npm packages including build tools and builds the Windows installer. It uploads the installer only if the Windows shell’s Rust tests also pass. A separate job tests the server on macOS. Check every job for the exact commit, even if the installer is available. Nothing is published automatically. See the [review of delivery, error messages and recovery](security-review.md).

Devkit’s `check` runs separately. Shared checks still need Rust support in the test environment, a trial run following fixer’s procedure, approved changes to pipeline and fixer, and limited GitHub permissions from you. See the [setup guide](https://github.com/KarlssonChristoffer/devkit/tree/main/templates/checks). Keep keys out of Styr. `main` has no branch protection. The person handling the change must verify your approval.

<a name="030-på-windows"></a>

## Windows 0.3.0
<!-- covers: server/src/trust.rs, server/src/store.rs, app/src/parts/NewThread.svelte, shell/src/main.rs, shell/capabilities/window.json -->

- Styr asks whether you trust a new local folder unless Styr or Claude Code already trusts it. Local trust extends to subfolders. Check the full path because project settings can run programs at startup.
- Select **Separate copy** in the root of a local Git project with at least one commit. When you send your message, Claude Code creates a working copy on its own branch from committed code. Commit any changes you want to include first. The next message continues in that copy. If the start was interrupted and the project has since been moved or replaced, Styr refuses to send again from the old path. Put the original project back, or start a new thread. If Styr never recorded which project it was, even putting it back cannot confirm it. Your message stays in the thread. Check the folder and any earlier work in `.claude/worktrees`, then start a new thread in the right folder.
- Click a local folder to open it in File Explorer. Styr displays remote folders as text. Trusting a folder grants no admin rights.
- When upgrading from 0.2.0, use the 0.2.0 executable with `--quit` to stop the old server before replacing it. Close the window first, confirm that `styrd` has stopped and follow the [backup steps](#återställning). Starting with 0.3.0, the server locks its data folder for as long as it runs.

<a name="återtagna-meddelanden"></a>

## Taking back messages

If you switch threads while taking back a message, Styr returns it to the original thread’s draft when the server confirms the withdrawal. Existing draft text should stay intact. You cannot approve a request after its agent has stopped.

## Keeping draft images

Saved images can return when you reopen Styr with the same profile and local key. A recovery copy marked **Local edits from this tab** belongs to that tab. Save the text and original images elsewhere before closing it. Closing a tab can leave image data on your device even if you can no longer open the copy.

If Styr is still saving or warns that storage is full, keep the window open. Copy the text and keep the original image files before reloading or leaving. Free some space and check that all attachments are present before sending. Text can survive even when an image is missing.

Before switching to an older version, finish or copy your drafts and check messages waiting to be sent. Older versions may be unable to read saved images.
