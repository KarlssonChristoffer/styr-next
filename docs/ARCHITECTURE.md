# Architecture and verification
<!-- för: agent -->
<!-- covers: app/src/, server/src/, server/tests/, shell/, build.sh, tests/, .github/workflows/styr.yml -->

## Boundaries

The Svelte window owns drafts, pending receipts and rendering. Tauri owns native window integration and finding the server. The server owns SQLite, per-thread serialization and child processes. HTTP sends commands. WebSocket revisions let the window detect missed updates and reread the affected thread. Keep Claude stream handling in claude.rs and threads.rs. Keep SSH quoting and forwarding policy in ssh.rs. Machine aliases, admin credentials and provider secrets stay outside the program.

A send is accepted after one SQLite transaction for its UUID, pictures and item. Only then announce it and start the agent. This protects retries of accepted messages, not exactly-once execution by the remote process. A waiting message moves in the history when the agent reads it or the turn ends. Removal and insertion share one transaction, and the window hears about it only after the commit. If it fails the message keeps its old place. Removing a cancelled message also removes its pending move so the end of the turn cannot bring it back. The test withdrawn_before_turn_end_stays_withdrawn checks that the other message still moves. The initial thread creation and the subsequent send are separate. Lost acknowledgement of creation needs human reconciliation. Do not retry automatically. Backward compatibility covers legacy stop requests and the asked flag. Keep the 30-day support window, review dated fallbacks before removal.

## Pending messages and resync

The reactive outbox stores a per-record order. Old records without an order precede newer records. Ignore inherited object keys when restoring malformed storage. A successful manual retry can be a duplicate without a WebSocket notification, so reconcile the loaded thread after that receipt. If a revision is missing during snapshot replay, fetch once more before showing a synchronization error. See app/src/lib/outbox.test.ts and talk.test.ts.

At server startup an indexed SQLite update marks user items still sending or queued as failed, even between turns in idle threads. The same transaction restores visibility for interrupted sends and reconciles every thread's unsent count against the partial failed-message index, including a withdrawal that left zero rows. Only changed counts or interrupted sends cause thread writes. See server/tests/unsent_count.rs. Only the user can retry or withdraw these items. Read messages and attachments stay in place. The pending index, recovery update and count skip malformed item JSON. A damaged history still fails explicitly when read. See server/tests/sending_restart.rs for two consecutive restarts without a listener or engine.

The optional SQLite benchmark uses synthetic data. Run `cargo test --release --locked -p styrd --lib history_speed -- --ignored --nocapture`. It excludes HTTP, the webview and rendering.

## Reading the window
<!-- covers: app/src/app.css, app/src/parts/, tests/window.test.cjs -->

Thread rows pair the task with its time, then the project with activity. Commands have their own line. Selection uses a filled background. The list scales to the window until resized manually. Double-clicking the divider restores automatic sizing. Permission keyboard shortcuts respond only inside the question card or empty message textarea. Search and menus must never submit a decision. Pending approvals show the thread project beside the request. The folder trust prompt shows its path once and explains why sending is disabled. On short windows section headings scroll with the list and the permission area leaves room for the original instruction. Marks distinguish running from waiting without animation. One-time grants are explicitly labeled. The header, transcript and input line up in a single column. The composer stays at the bottom. Short conversations start under the heading. Decisions follow the explanation while free text stays in the composer. The trust prompt can reopen the same folder picker. Menus choose a side with room and constrain their size to the viewport. A result label separates the last answer from earlier work. Markdown tables fill the reading column and scroll locally if necessary.

## Evidence

- server/tests/threads.rs uses real HTTP and WebSocket on ephemeral loopback with a fake engine. Ask before opening local ports. Never attach a test to an installed Styr. server/tests/ssh.rs checks persisted remote paths. Unit tests in threads.rs force a SQLite rollback, both when a message arrives and when it moves, and check that typing never launches SSH.
- app/src/lib tests cover state, messages, markdown and remote paths. tests/package.test.mjs checks workspace paths and version agreement.
- For a port-free UI probe, build the app and copy app/dist and tests/window.test.cjs into a temporary directory in workshop, keeping their paths. Run `NODE_PATH=/usr/local/lib/node_modules/@playwright/cli/node_modules node tests/window.test.cjs`. It intercepts HTTP and WebSocket inside Firefox, Chrome and WebKit. It checks SSH selection, interrupted draft recovery and new text typed while a request fails. It also checks the position of a short conversation, Ctrl+J to a waiting remote thread, compact window controls and search. Set SHOTS to a file prefix to save Chrome screenshots of both fixture conversations. It cannot certify native behavior, connectivity or authentication.
- Before a desktop release use the signed-in engine in a private scratch project. Check actual consent, denied actions, close/reopen, stop, crash and restart. Collect no raw prompts, credentials or profile files. Test upgrade and restore separately. Record the exact commit and outcomes in the PR.
- CI uses read-only checkout, pinned actions and locked dependencies. Packaging needs the window and both Linux and Windows server tests. macOS remains a separate required review result. Review CI edits and dependency changes manually. Never install a package from an unreviewed branch on a live machine.

## Folder approval and agent checks
<!-- covers: server/src/trust.rs, server/src/ssh.rs, server/tests/live.rs, server/tests/threads.rs, shell/build.rs, shell/capabilities/window.json -->

On local and SSH launches, including resume, claude.rs appends a short description of the Styr window with --append-system-prompt. Archiving stays a user action in Thread.svelte once work stops (Arkivera or Ctrl+E). No tool or settings change is involved.

Canonical local paths inherit approved ancestors. Remote addresses match one stored string exactly. No SSH warmup, remote worktree request or native file manager opening for remote paths. Check trust before Git file suggestions and before resuming the process. A change to a host alias or a remote symlink cannot be detected from the stored address alone.

The opt-in test with a real agent is separate from CI. Run only on a signed-in development machine with permission to use the account. Run `cargo test --locked -p styrd --test live -- --ignored --nocapture`. It creates an empty Git project, asks Claude for a working copy, stops the engine, opens the same SQLite file again, and checks remembered context and the exact working directory. No listener or installed instance is needed. It does not exercise Tauri, the installer or GitHub authentication.

The browser probe also holds a withdrawal open while the user changes threads. Acknowledged returns go to the composer currently mounted for the original thread, or to its saved draft and in-memory pictures. The outgoing store keeps one entry per UUID. Reconnecting never replays unconfirmed user actions automatically.
