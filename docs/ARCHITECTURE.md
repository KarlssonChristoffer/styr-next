# Architecture and verification
<!-- för: agent -->
<!-- covers: app/src/, server/src/, server/tests/, shell/, build.sh, tests/, .github/workflows/styr.yml -->

## Boundaries

The Svelte window owns drafts, pending receipts and rendering. Tauri owns native window integration and finding the server. The server owns SQLite, per-thread serialization and child processes. HTTP sends commands. WebSocket revisions let the window detect missed updates and reread the affected thread. Keep Claude stream handling in claude.rs and threads.rs. Keep SSH quoting and forwarding policy in ssh.rs. Machine aliases, admin credentials and provider secrets stay outside the program.

A send is accepted after one SQLite transaction for its UUID, pictures and item. Only then announce it and start the agent. This protects retries of accepted messages, not exactly-once execution by the remote process. A waiting message moves in the history when the agent reads it or the turn ends. Removal and insertion share one transaction, and the window hears about it only after the commit. If it fails the message keeps its old place. Engine cancellation leaves a failed item. Cancellation before the first read can arrive without a result. Only release a provisional turn when no unread messages remain. A system init or a started command keeps the turn stoppable until its result, even if the command has already completed. A late completion of a previous read cannot keep a provisional turn alive. See stop_after_withdrawal_reaches_the_engines_own_turn in server/tests/threads.rs. Only the withdrawal request deletes it, clears its pending move and broadcasts removal after SQLite confirms one deletion. A failed deletion leaves the text and pictures available for another attempt. The test withdrawn_before_turn_end_stays_withdrawn checks that the other message still moves. When a stop times out, the replacement skips messages marked for withdrawal. Only the withdrawal request can delete them. If it times out first, they remain recoverable as unsent when the engine stops. See taken_back_while_a_deaf_agent_is_replaced in server/tests/threads.rs. The initial thread creation and the subsequent send are separate. Lost acknowledgement of creation needs human reconciliation. Do not retry automatically. Backward compatibility covers legacy stop requests and the asked flag. Keep the 30-day support window, review dated fallbacks before removal.

## Starting the desktop server
<!-- covers: shell/src/main.rs, shell/src/startup_test.rs, server/src/main.rs -->

Each window takes an exclusive OS lock on `startup.lock` in the data directory before deciding whether to launch. The empty file may remain after exit. Only its held lock matters. If `styrd` holds its separate lifetime lock, wait for the existing health check, including while its database opens. Otherwise release the probe on the lifetime lock, clear the previous error and launch. Hold the startup lock through readiness or failure so a second window cannot overwrite `error.txt` with a competing bind error. Waiting and startup share the 15-second deadline. A real port collision still returns the server's diagnostic.

On Windows, prepare the debug server and shell sidecar as in build.sh using the debug profile, then run `cargo test --locked -p styr startup_test::simultaneous_starts -- --ignored --exact --nocapture` with permission for temporary loopback ports. The test uses a new profile, first occupies a port to check the error, then releases two independent processes together and checks both can connect to the same real server. It exercises the shell command without opening a WebView.

## Pending messages and resync
<!-- covers: app/src/lib/outbox.ts, app/src/lib/outbox.test.ts, app/src/lib/styr.svelte.ts, app/src/lib/styr.svelte.test.ts, app/src/lib/drafts.svelte.ts, tests/withdraw-recovery.test.cjs -->

The window starts with an empty outbox. After identifying the server, use the same key digest as drafts for every outbox read, write and deletion (`server-outgoing:<digest>:<uuid>`). Changing ports keeps this identity within the same browser origin. Restoring a database with a different key creates a separate outbox, even for identical thread IDs and UUIDs. A key change during reconnect requires reopening the window. Leave unscoped `outgoing:*` records untouched and hidden because their owner cannot be established. Only recover those manually after confirming their origin. Like drafts, these local copies include unencrypted pictures and are outside database backups.

For the separate two-server probe, use the isolated setup below with Node supporting `node:sqlite` backup and three temporary loopback ports. Run `node tests/withdraw-recovery.test.cjs --outbox`. It copies the SQLite database without the key, blocks initial sends in a shared browser profile, checks removal on the second server and verifies one manual retry with the original UUID and exact GIF on the first.

The reactive outbox stores a per-record order. Old records without an order precede newer records. Ignore inherited object keys when restoring malformed storage. A successful manual retry can be a duplicate without a WebSocket notification, so reconcile the loaded thread after that receipt. If a revision is missing during snapshot replay, fetch once more before showing a synchronization error. See app/src/lib/outbox.test.ts and talk.test.ts.

A broken connection and each new hello end the window's previous generation of reads. Unanswered thread reads, planned rereads and undrawn text are left behind, so they cannot block or end a newer read. A late state, history or read error from an older generation changes nothing. News waits from hello until that connection's own state arrives. The open thread's history stays visible while it is read again, but never takes in new messages, because a restarted server counts its revisions from the beginning. When history fails to load, hide stale decisions and keep the composer editable without sending. The next thread event retries once. After another failure use Refresh history or reconnect. Only an open request in current history can be answered. A user's own requests are not cancelled by a reconnect, and a receipt lookup that began from a complete snapshot may finish, since receipts are permanent. See app/src/lib/reconnect.test.ts.

A background request may be saved before its thread switches from idle to waiting. At startup the partial open_questions index also identifies these interrupted threads. Only interrupted histories are loaded for cleanup. Their open questions become gone before the window can route new text to an expired request. The general pending-message pass excludes interrupted threads. Decode each interrupted history first, then commit closed items, the restart notice, the unsent count and the unread failed state in one SQLite transaction per thread. A write failure rolls everything in that thread back for the next start. An unreadable interrupted history retains all its rows for recovery after repair. The question_recovery_rolls_back tests inject failures at the notice and status writes. See background_question_saved_before_thread_status_expires_on_restart in server/src/threads.rs.

At server startup an indexed SQLite update marks user items still sending or queued as failed, even between turns in idle threads. The same transaction restores visibility for interrupted sends and reconciles every thread's unsent count against the partial failed-message index, including a withdrawal that left zero rows. Only changed counts or interrupted sends cause thread writes. See server/tests/unsent_count.rs. Only the user can retry or withdraw these items. Read messages and attachments stay in place. The pending index, recovery update and count skip malformed item JSON. A damaged history still fails explicitly when read. If an interrupted thread has an undecodable item, list it as failed in memory and reject access, including warmup and sends. Keep its interrupted state on disk for recovery after repair. Other database errors still propagate. Search skips malformed JSON and non-text values so healthy threads remain searchable. See server/tests/sending_restart.rs for two consecutive restarts without a listener or engine.

The optional SQLite benchmark uses synthetic data. Run `cargo test --release --locked -p styrd --lib history_speed -- --ignored --nocapture`. It excludes HTTP, the webview and rendering.

## Reading the window
<!-- covers: app/src/app.css, app/src/parts/, tests/window.test.cjs, tests/read-thread.test.cjs, tests/approval-style.test.cjs, tests/take-back.test.cjs -->

The window and sample preview use English even with a Swedish browser locale. Dates and times use en-GB in the device's time zone. Keep agent output, command descriptions and user messages in their original language. A message matching the retry prompt still shows its text and images. Permission scope describes what choosing “Allow in this thread” would grant before the user decides. Both Swedish and English server messages identify a pending queue warning or an unexpected Claude Code exit.

The header uses the folder picker’s “Separate copy” label for worktrees, whether the folder name is clickable or plain text. Show all and Show less expand and collapse long messages without changing their text.

Take back restores a queued or failed message to the composer after a successful withdrawal. Remove discards a local outbox entry. Only the original queue warning for this thread clears when the last waiting message is withdrawn.

The workspace uses neutral graphite surfaces, restrained separators and small status lights. The active row also has a stronger title. Thread rows pair the task with its time, then the project with activity. A narrow list moves status below the project, even in a manually resized panel. A command request is summarized in the list and shown in full at the decision. Selection uses the same grey fill in every state. Right-hand lights supplement the text (amber for attention, blue for unread, a hollow ring for work, red for failure). The list scales to the window until resized manually. Double-clicking the divider restores automatic sizing. Permission keyboard shortcuts respond only inside the question card or empty message textarea. On decision buttons, arrow and number keys move focus with the highlight so Enter activates the displayed action. Escape returns focus from a selected button to the composer. Search and menus must never submit a decision. Pending approvals show the thread project beside the request. The folder trust prompt shows its path once and explains why sending is disabled. On short windows section headings scroll with the list and the permission area leaves room for the original instruction. Marks distinguish running from waiting without animation. One-time grants are explicitly labeled. The header, transcript and input line up in a single column. The composer stays at the bottom. Its textarea recalculates the number of visible lines on resize. Model and permission choices expose the current value by accessible description. Keyboard navigation scrolls only the options, keeping the page in place. Short conversations start under the heading. Decisions follow the explanation while free text stays in the composer. The trust prompt can reopen the same folder picker. Menus choose a side with room and constrain their size to the viewport. A result label separates the last answer from earlier work. Markdown tables fill the reading column and scroll locally if necessary.

## Stopping the server
<!-- covers: shell/src/main.rs, shell/tests/quit.rs, shell/installer.nsh -->

`styr --quit` returns 0 after observing both `startup.lock` and the server's `lock` free for half a second. The launcher can hold the first before the server owns the second. Defer stop requests during launch. A missing port never proves shutdown. An unreadable lock or a lock still held after 15 seconds means failure. Closing the window first can take up to 5 more seconds.

Remember the port that acknowledged a stop. A changed port can indicate a replacement even if polling missed the lock handover. An observed release of the server lock also permits a fresh request on the same port, including during another launch. Without either signal, do not repeat an acknowledged request. Fail if the lock stays held.

Each request requires a fresh unauthenticated `/health` response with HTTP 200 and a nonempty `styr` version string in JSON. Recheck both locks and the port before sending the key. These checks do not authenticate the process. A program imitating Styr on an old port could receive the key. A Styr server with another data folder rejects it and keeps running.

`--quit` cannot see a server that has not taken the lock within that half second, or version 0.2.0, which has no lock. `installer.nsh` runs the installed program, so an upgrade uses the previous version's `--quit`. It ignores the exit code and continues after a failure.

Windows CI runs `cargo test --release --locked -p styr` after `build.sh`. The ordinary tests use private data folders without listening on ports. The same job then runs only the ignored two-process startup test above on loopback. A failure or zero matching tests stops the upload.

## Evidence

- server/tests/threads.rs uses real HTTP and WebSocket on ephemeral loopback with a fake engine. Ask before opening local ports. Never attach a test to an installed Styr. server/tests/ssh.rs checks persisted remote paths. Unit tests in threads.rs force a SQLite rollback, both when a message arrives and when it moves, and check that typing never launches SSH.
- app/src/lib tests cover state, messages, markdown and remote paths. tests/package.test.mjs checks workspace paths and version agreement.
- Before a desktop release use the signed-in engine in a private scratch project. Check actual consent, denied actions, close/reopen, stop, crash and restart. Collect no raw prompts, credentials or profile files. Test upgrade and restore separately. Record the exact commit and outcomes in the PR.
- CI uses read-only checkout, pinned actions and locked dependencies. Packaging needs the window and both Linux and Windows server tests. After the installer is built, the Windows job runs the shell's Rust tests (`cargo test --release --locked -p styr`) with the same server binary and window files; a failure stops the upload. macOS remains a separate required review result. Review CI edits and dependency changes manually. Never install a package from an unreviewed branch on a live machine.

### Four browser probes without a listener

From the same clean checkout, run `npm ci --prefix app` and `npm run build --prefix app`. From the repository root,
pack the built window and tests together with `tar -cf probes.tar app/dist tests`. Copy `probes.tar` into a fresh private
temporary directory in workshop. In that directory, use the existing Playwright installation and run the entire block
in a separate shell. A missing file or failed probe must fail the run.

```sh
tar -xf probes.tar || exit 1
export NODE_PATH=/usr/local/lib/node_modules/@playwright/cli/node_modules
for probe in tests/window.test.cjs tests/read-thread.test.cjs tests/approval-style.test.cjs tests/take-back.test.cjs
do
    node "$probe" || exit 1
done
```

All four probes intercept HTTP and WebSocket traffic in Firefox, Chrome and WebKit. Check all three results per file.

- `window` covers SSH selection, draft recovery, withdrawal across thread switches, layout, search and permission decisions.
- `read-thread` checks the unread list, scroll position, navigation to the next question and live completion.
- `approval-style` checks permission controls, keyboard focus and status placement at three widths.
- `take-back` checks competing notices and two confirmed withdrawals before the corresponding WebSocket removals.

Set `SHOTS` to a temporary file prefix for Chrome screenshots of the window fixtures and approval views in all three engines.
Remove the archive and temporary
copies after checking the results. These probes cannot certify native behavior, connectivity or authentication.

## Folder approval and agent checks
<!-- covers: server/src/threads.rs, server/src/bin/fake_claude.rs, server/src/trust.rs, server/src/ssh.rs, server/tests/live.rs, server/tests/threads.rs, shell/build.rs, shell/capabilities/window.json -->

On local and SSH launches, including resume, claude.rs appends a short description of the Styr window with --append-system-prompt. Archiving stays a user action in Thread.svelte once work stops (Arkivera or Ctrl+E). The server refuses archiving and skips the 30-minute idle shutdown while a sending or queued message needs the engine, even between turns. A question alone can still be archived. See archive_between_turns_keeps_the_queue_withdrawable in server/tests/threads.rs. No tool or settings change is involved.

Canonical local paths inherit approved ancestors. Remote addresses match one stored string exactly. No SSH warmup, remote worktree request or native file manager opening for remote paths. Check trust before Git file suggestions and before resuming the process. A change to a host alias or a remote symlink cannot be detected from the stored address alone.

The opt-in test with a real agent is separate from CI. Run only on a signed-in development machine with permission to use the account. Run `cargo test --locked -p styrd --test live -- --ignored --nocapture`. It creates an empty Git project, asks Claude for a working copy, stops the engine, opens the same SQLite file again, and checks remembered context and the exact working directory. No listener or installed instance is needed. It does not exercise Tauri, the installer or GitHub authentication.

## Taking a message back safely
<!-- covers: app/src/App.svelte, tests/take-back.test.cjs, app/src/lib/drafts.svelte.ts, app/src/lib/styr.svelte.ts, app/src/parts/Composer.svelte, app/src/parts/Thread.svelte, server/src/api.rs, server/src/store.rs, server/src/threads.rs, app/src/lib/withdrawal.test.ts, server/tests/threads.rs, tests/withdraw-recovery.test.cjs -->

Before POSTing a withdrawal, the window checks the authenticated `GET /api/threads/{id}/withdraw?uuid=…` response, downloads every picture and saves the message alongside the current draft. An older server without receipt support, a failed image fetch or a failed save blocks the POST. Keep the existing POST contract for older windows. Deploy the server and window together to get recovery.

The SQLite transaction deletes the unread row and inserts a `withdrawn` receipt containing only its thread ID and UUID. These identifiers stay in the database like send receipts. A retry or a history move never earns a withdrawal receipt. The window can use a successful POST directly. After a lost reply or reload, read the thread and verify the receipt for a missing UUID before restoring it. A socket removal alone is ambiguous: a move sends a removal and then the new row. Reconcile only from the unmodified server snapshot, never from history with buffered messages applied. Reject invalid revisions and unidentified rows before checking receipts. Only a complete, gap-free replay may request a follow-up read for a new removal of a pending message. A second gap reports a sync error and discards the replay, including its removals. Settle a recovery only if the saved entry is still the same one inside the write lock. A failed row may still be awaiting deletion. A failed receipt lookup leaves the pending copy for a later read. Never send recovered content automatically.

A single localStorage record holds each thread's text, base64 images and pending withdrawals by UUID. Recovery prepends the returned text and pictures to the latest draft and removes that pending entry in the same write. Clearing the draft removes an empty record. A server key digest scopes these records, including the new-thread draft and interrupted creation. Port changes keep this identity. A different key or browser profile cannot automatically recover these drafts. Leave unscoped legacy `draft:*` and `creating` entries untouched for manual recovery after checking ownership.

On pagehide, a reload can cancel a queued Web Lock. The tab checkpoints unsaved drafts in sessionStorage under the same server and thread key, with a revision and references to unchanged images, never a copy of the old record. Each changed shared record gets a fresh revision. For older records use a digest until the next save. A clear also marks its revision in the current history entry while the page is active, so a full session store cannot bring back sent text. No message content goes into history. On startup a later session edit takes priority over that clear. Apply each edit only to the same revision, then compare the entire observed record again under the usual lock. Pending withdrawals always come from shared storage. This protects a normal reload after an image has loaded. It cannot cover a crash, closing a tab, a file still being read or exhausted storage.

If a new image checkpoint exceeds session quota, try to save a text-only recovery notice under the same scoped session key. Keep it separate from the shared draft even if the shared revision changes. The composer blocks sending until dismissal. With no room for text a history marker can still warn about the missing edit. Dismissal discards only this notice. No other server’s checkpoint is evicted. If both history and session storage are unavailable, a reload can lose the edit without a warning. A file still loading is outside this protection.

Web Locks serialize writes for a record. A stale window cannot replace another window's newer saved value. Keep the unsaved window open and copy its changes before reloading. The same applies if storage fills up. The key digest provides namespacing only. Drafts are unencrypted browser data, subject to quota and site-data deletion, and are outside the server database backup.

For the opt-in browser test, use an isolated workspace with the built app, Playwright and its three browsers. With permission for temporary loopback ports, run `cargo build --locked -p styrd --bins` and `node tests/withdraw-recovery.test.cjs` from the root with the same Cargo target directory. It starts a private server and fake agent and checks lost responses, reloads, a stale second window, thread changes, rejection, replacing large images, a confirmed send with full session storage, an image competing with another server’s checkpoint, quota and a simulated older server. The four listener-free probes above remain separate.

The outgoing store keeps one entry per UUID. Reconnecting never replays unconfirmed user actions automatically.
