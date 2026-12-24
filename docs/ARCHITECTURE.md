# Architecture and verification
<!-- för: agent -->
<!-- covers: app/src/, server/src/, server/tests/, shell/, build.sh, tests/, .github/workflows/styr.yml -->

## Boundaries

The Svelte window owns drafts, pending receipts and rendering. Tauri owns native window integration and finding the server. The server owns SQLite, per-thread serialization and child processes. HTTP sends commands. WebSocket revisions let the window detect missed updates and reread the affected thread. Keep Claude stream handling in claude.rs and threads.rs. Keep SSH quoting and forwarding policy in ssh.rs. Machine aliases, admin credentials and provider secrets stay outside the program.

A send is accepted after one SQLite transaction for its UUID, pictures and item. Only then announce it and start the agent. This protects retries of accepted messages, not exactly-once execution by the remote process. The initial thread creation and the subsequent send are separate. Lost acknowledgement of creation needs human reconciliation. Do not retry automatically. Backward compatibility covers legacy stop requests and the asked flag. Keep the 30-day support window, review dated fallbacks before removal.

## Evidence

- server/tests/threads.rs uses real HTTP and WebSocket on ephemeral loopback with a fake engine. Ask before opening local ports. Never attach a test to an installed Styr. server/tests/ssh.rs checks persisted remote paths. Unit tests in threads.rs force a SQLite rollback and check that typing never launches SSH.
- app/src/lib tests cover state, messages, markdown and remote paths. tests/package.test.mjs checks workspace paths and version agreement.
- For a port-free UI probe, build the app and copy app/dist and tests/window.test.cjs into a temporary directory in workshop, keeping their paths. Run `NODE_PATH=/usr/local/lib/node_modules/@playwright/cli/node_modules node tests/window.test.cjs`. It intercepts HTTP and WebSocket inside Firefox, Chrome and WebKit. It checks SSH selection, interrupted draft recovery and new text typed while a request fails. It cannot certify native behavior, connectivity or authentication.
- Before a desktop release use the signed-in engine in a private scratch project. Check actual consent, denied actions, close/reopen, stop, crash and restart. Collect no raw prompts, credentials or profile files. Test upgrade and restore separately. Record the exact commit and outcomes in the PR.
- CI uses read-only checkout, pinned actions and locked dependencies. Packaging needs the window and both Linux and Windows server tests. macOS remains a separate required review result. Review CI edits and dependency changes manually. Never install a package from an unreviewed branch on a live machine.
