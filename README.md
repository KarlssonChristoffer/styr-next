# Styr

Styr is a Windows app for working with Claude Code. Start a thread in a project folder, see what the agent is doing and respond when it needs a decision. You can close the window and pick up the same thread later.

**Preview 0.3.0** · This build uses English by default.

## Install on Windows

1. Install Claude Code and sign in on this PC. Styr uses your existing Claude Code account and permission rules. The window also needs Microsoft Edge WebView2.
2. In [GitHub Actions](https://github.com/KarlssonChristoffer/styr-next/actions/workflows/styr.yml), open the **styr** run for the commit you want. Check that **window, both server jobs and installer passed**. The macOS job is normally skipped. Download and extract the `styr-windows` artifact. It’s available for seven days. The installer is unsigned.
3. **If you’re upgrading**, this preview shares its app identity and data folder with earlier Styr Next builds. Before installing, follow these steps in order.

   - Finish active work and close the window. The server keeps running.
   - From the current installation folder, run `(Start-Process .\styr.exe --quit -Wait -PassThru).ExitCode` in PowerShell. If you use `STYR_HOME`, keep it set to the same folder so you stop the right server. Any result other than 0 means the server may still be running, so wait and try again. Older builds can show 0 too early. Confirm that server has stopped. For 0.2.0, use the 0.2.0 executable.
   - [Back up the entire data folder](docs/DRIFT.md#återställning) to private storage and keep the previous installer.
4. Run the extracted `.exe` and open Styr.

## Start your first thread

Use a local test folder containing a short `README.md` you’re comfortable sharing with Claude Code.

1. Select **New thread** or press **Ctrl+N**. Open **choose folder** or the current folder name. Select **Choose another folder** and browse to your test folder.
2. If Styr asks **Do you trust …?**, check the full path before choosing **Yes, trust this folder**. Local trust extends to subfolders. Project settings can run programs when the agent starts.
3. Open the permissions menu beside the model selector. It shows **Permissions** or the current mode. Choose **Ask first**. Enter the following request and press **Enter** to start the thread.

   > Read README.md and suggest one improvement. Don’t edit any files. Wait for my reply.

4. After the suggestion appears, close the window and reopen Styr. Select the same thread and ask “Why would that help?” You should see the suggestion and your reply together in one thread.

If the first send is interrupted, send the restored message again unchanged. Styr opens the thread if it was already created. If you change the message, folder or settings, check whether the thread already exists first. You may need to reattach any images.

## Further reading

- [First working day and project goals](docs/PROJECT.md)
- [Operations, security and recovery](docs/DRIFT.md)
- [Working on another machine over SSH](docs/STYR-SSH.md)
- [Instructions for coding agents](AGENTS.md)
- [Architecture and verification](docs/ARCHITECTURE.md)

## Development

Use Node.js 24, npm and a Rust toolchain that supports the 2024 edition. On Windows, use Git Bash and install MSVC, the Windows SDK and WebView2. Run these commands from the repository root.

```sh
npm ci --prefix app
node --test tests/package.test.mjs tests/delivery.test.mjs
npm run check --prefix app
npm test --prefix app
cargo fmt --check -p styrd
cargo clippy --locked -p styrd --all-targets -- -D warnings
cargo test --locked -p styrd
bash build.sh
```

The Windows installer is in `target/release/bundle/nsis/` by default. If you set `CARGO_TARGET_DIR`, look under `release/bundle/nsis/` in that directory.

## Project history

This repository began with a plan. The initial code came from `ny-styr` at `57b54c8` in `KarlssonChristoffer/styr`, with SSH server support from `b83224c`, the SSH interface from `0cd3c19` and follow-up changes through `ee88979`. The original Hub remains in the old repository. Later changes there do not carry over automatically.
