# Styr

**In one sentence:** Styr is the window where I start, follow, steer and finish my coding agents without needing a terminal.

## What matters

1. The chat feels at least as fast and clear as Claude Code. I can always see what is happening and whose turn it is.
2. Nothing gets lost. A thread survives closing the window, restarting Styr and restarting the computer.
3. A few things done really well are better than many half-finished ones.

**Not trying to be:** monitoring, logs, statistics, machine management, a key vault, pull request review or a separate
way to give agents rules. Those already exist elsewhere. Styr uses the agent as installed, with its own
rules, commands and sign-in.

## Any agent, any harness

Styr must work with any coding agent and any harness, meaning the program that runs the agent. This is a requirement, set on
2026-12-24.

**Today only Claude Code works.** `server/src/claude.rs` is the only engine, and `server/src/threads.rs` reads Claude's
`stream-json` messages directly. Finding the program, permission modes, "Allow in this thread", folder trust, separate copies and
SSH starts are also built around Claude Code, and so are the window's tool names, model names and error texts. The parts of
[AGENTS.md](../AGENTS.md) and [ARCHITECTURE.md](ARCHITECTURE.md) that name Claude are written for this code. Their rules still
apply, but they don't limit which agents Styr is for.

**How to get there is not decided.** One proposal is a common engine interface in the server, with Claude Code as one engine and
the [Agent Client Protocol](https://agentclientprotocol.com) (ACP) as a way to reach others. Don't build it, or add a dependency
for it, before Christoffer has said yes. Until then, avoid spreading Claude-specific details to more places than a change needs.

## Windows first

Windows comes first. That is what the app is packaged for and where it has to be proven. Agents should still work on Linux and Mac, so keep the code
and tests for both. The server tests on Linux are among the required jobs. Mac is not actively built for now, and its server tests run only
when someone starts them by hand. Until such a run has passed, don't say that a change works on Mac.

## What the new version should be able to do

This repository contains only the new Styr. The old Hub remains in the public repository.

- [ ] Start a thread: choose a folder, write, send.
- [ ] See right away what is happening: starting, thinking, writing, running a command, waiting for me.
- [ ] Steer the work midway without interrupting it, and stop it when I want.
- [ ] Answer questions, approve or deny, and read a plan before it runs.
- [ ] See all threads by whose turn it is: my turn, working, done.
- [ ] Continue a thread after Styr or the computer has restarted.
- [ ] A real task goes from prompt to pull request on Windows.
- [ ] Threads on another machine over regular SSH. Nothing about a particular machine or network is written into the code.
- [ ] Dictation.
- [ ] Run a thread with an agent other than Claude Code.

**Left out on purpose:** self-updating, sharing keys between machines, custom background agents, statistics, themes, the phone app.

## What good looks like

- Follow the boundaries for the server, window and shell in AGENTS.md.
- Each file does one thing. No feature is built before the list above needs it.

## Decided

- 2026-12-24: Styr talks directly to the `claude` program (`stream-json`), not through an intermediate layer. Short trials produced the first
  text after 1.2–2.2 s from a cold start and 0.6–0.7 s in a thread that was already running. The old Styr's log showed 8.8 and 3.7 s to
  the first sign of life, with longer, real prompts. This is how Styr reaches Claude Code. It doesn't make Styr
  [Claude only](#any-agent-any-harness).
- 2026-12-24: "Allow in this thread" uses Claude Code's own rules. Styr does not interpret commands itself.
- 2026-12-24: A small server holds the threads and a window shows them, so work continues when the window is closed.

<a id="första-arbetsveckan"></a>

## First working week

[How we coordinate the work and hand over to the next session](SAMORDNING.md).

1. Start with a local trial task from prompt to PR. Deny an action and check that it is not carried out. Then try a restart and an interruption. Hold off on 1.0 until installation, recovery and the whole chain with a real agent have worked.
2. Keep a real agent active during the work session. When you need to switch to the terminal, note exactly what you were trying to do, what you saw and what you expected. Do not leave private conversations in an issue.
3. Time ten identical prompts from a cold start and ten in an open thread on the same computer, model and folder. Separate the time to visible confirmation from the time to the agent's first text. Note the median and the slowest attempt. Compare with the same task directly in Claude Code. The older figures above come from different prompts.
4. Prioritize lost work, incorrect permissions, hangs and recurring friction. Follow up after a week on how often you had to leave Styr and why. Let other ideas wait.

## Tested in version 0.3.0

- [x] A real Claude agent created its own working copy in an empty Git project on Windows. After the engine was restarted and the database reopened, it continued in the same directory and remembered the test word.
- [x] SSH folder approval and text recovery were tested in Firefox, Chrome and WebKit with simulated server responses.
- [ ] Try the installed window on the PC with a real work task from prompt to PR. Also test restarting the computer.
- [ ] Before trying it in workshop, [check how Styr finds Claude Code over SSH](STYR-SSH.md#kontrollera-startvägen-i-workshop).
