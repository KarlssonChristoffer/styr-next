# Styr

The window where Christoffer starts, follows, steers and finishes coding agents. `docs/PROJECT.md` says what matters and what
is next. Keep the former Hub implementation outside this repository.

## Commands

- First run `npm ci --prefix app`. From root: `node --test tests/package.test.mjs`, `cargo clippy -p styrd --all-targets -- -D warnings`, `cargo test -p styrd`, and in `app/`: `npm run check`, `npm test`
- Try it without spending anything: run `styrd` with `STYR_HOME` (a scratch folder), `STYR_PORT`, `STYR_DEV_ORIGIN=http://127.0.0.1:1430`,
  `STYR_CLAUDE=<target>/debug/fake_claude` and `FAKE_PACE=12`, then `npm run dev` in `app/` and open `/#port=…&token=<STYR_HOME/token>`.
  The words the pretend agent reacts to are listed at the top of `server/src/bin/fake_claude.rs`.
- Installer: `./build.sh`

## Layout

- `server/`: `styrd`, the threads. `claude.rs` starts Claude Code and speaks its `stream-json`; `threads.rs` turns that into
  items, one lock per thread; `store.rs` is SQLite; `api.rs` is the only way in. It outlives the window.
- `app/`: the window, Svelte 5. `lib/styr.svelte.ts` holds the state, `lib/talk.ts` applies the server's messages,
  `lib/words.ts` has the words for what an agent does. `parts/` is what you see.
- `shell/`: the Windows program around it, Tauri. It starts `styrd` and hands the page its port and key.

## Decisions a linter can't make

- The server folds the engine's stream into whole items. The window never sees raw events.
- Every message about a thread has a number (`rev`). A window that misses one reads the thread again. Never send one without it.
- What the user wrote is never lost: shown before it is sent, kept with a way to send it again when it fails.
- Permissions are Claude Code's own. "Allow in this thread" sends back its own suggestion with `destination: session`. Never match
  commands here, never write to the user's Claude settings, never offer a mode that skips every question.
- Every API call needs the token, also from this computer. No page address counts as a key.
- Nothing about one user's machines or network in the code.
- Words in the window are Swedish and plain. Colour means state, or is the one accent.

## Boundaries

- `main` gets a change through a pull request that Christoffer has said yes to. Nobody merges their own.
- Ask before adding a dependency.
- Tests use `fake_claude`. A change to how Claude Code is spoken with is also tried against the real one, in a scratch repo.
