# Styr

The window where Christoffer starts, follows, steers and finishes coding agents. `docs/PROJECT.md` says what matters and what
is next. Keep the former Hub implementation outside this repository.

## Commands

- First run `npm ci --prefix app`. From root: `node --test tests/package.test.mjs`, `cargo clippy -p styrd --all-targets -- -D warnings`, `cargo test -p styrd`, and in `app/`: `npm run check`, `npm test`
- Try it without spending anything: run `styrd` with `STYR_HOME` (a scratch folder), `STYR_PORT`, `STYR_DEV_ORIGIN=http://127.0.0.1:1430`,
  `STYR_CLAUDE=<target>/debug/fake_claude` and `FAKE_PACE=12`, then `npm run dev` in `app/` and open `/#port=…&token=<STYR_HOME/token>`.
  The words the pretend agent reacts to are listed at the top of `server/src/bin/fake_claude.rs`.
- Change the window and see it at once: `node tools/gui.mjs`. Check a finished change: `node tools/gui.mjs check`. See `docs/GUI.md`.
- Installer: `./build.sh`

## Layout

- `server/`: `styrd`, the threads. `claude.rs` starts Claude Code and speaks its `stream-json`; `threads.rs` turns that into
  items, one lock per thread; `copy.rs` finds a thread's separate copy again and `identity.rs` tells its project from another at the same path; `store.rs` is SQLite;
  `threads/handover.rs` moves a conversation to and from a terminal, `conversations.rs` finds earlier ones and only reads;
  `api.rs` is the only way in. It outlives the window.
- `app/`: the window, Svelte 5. `lib/styr.svelte.ts` holds the state, `lib/talk.ts` applies the server's messages,
  `lib/words.ts` has the words for what an agent does. `parts/` is what you see.
- `shell/`: the Windows program around it, Tauri. It starts `styrd` and hands the page its port and key.

## Decisions a linter can't make

- The server folds the engine's stream into whole items. The window never sees raw events.
- Every message about a thread has a number (`rev`). A window that misses one reads the thread again. Never send one without it.
- What the user wrote is never lost: shown before it is sent, kept with a way to send it again when it fails.
- Permissions are Claude Code's own. "Allow in this thread" sends back its own suggestion with `destination: session`. Never match
  commands here, never write to the user's Claude settings, never offer a mode that skips every question.
- Check local trust before starting the engine, including a resumed one. Remote approval is for an exact SSH address. Never inherit it from local trust, or run Git in an unapproved remote folder.
- Only a local Git project can request an engine-created working copy. Preserve remote paths and never pass them to the local file manager.
- The server holds its data lock for its lifetime. Never ask an installed instance to close in an isolated test.
- Every API call needs the token, also from this computer. No page address counts as a key.
- Nothing about one user's machines or network in the code.
- Use plain English by default for product text, examples and user documentation. Preserve user text and agent replies exactly as written. Colour means state, or is the one accent.

## Boundaries

- `main` gets a change through a pull request that Christoffer has said yes to. Nobody merges their own.
- Ask before adding a dependency.
- Tests use `fake_claude`. A change to how Claude Code is spoken with is also tried against the real one, in a scratch repo.

## Change process

- Read docs/PROJECT.md and docs/ARCHITECTURE.md. Keep the relevant sections and their covers current. Record user-visible proof and any unverified step in the PR.
- Use one branch and worktree per task. Commit and push working steps. Write a failing regression test first. Check each exit code. Run devkit check and read check --rules. When Windows lacks the linters, verify the commit in a temporary workshop checkout. The shared fixer is not connected.
- Use isolated scratch data. Ask before ports or system changes. Never print keys or full agent logs. Never use an administrator SSH profile. STYR_CLAUDE disables remote execution. No testing against live services.
- Review independently against scope, tests, security and docs. Keep the PR in draft while incomplete. Wait for all jobs on the reviewed head, including macOS. No self-merge or automated approval.
