# What we have tested in Styr
<!-- för: Christoffer -->
<!-- covers: docs/PROJECT.md, server/tests/, server/src/threads.rs, server/src/claude.rs, server/src/ssh.rs, server/src/main.rs, shell/src/main.rs, app/src/lib/, app/src/parts/, tests/, .github/workflows/styr.yml -->

**This record is based on [#4, `09c2ad22`](https://github.com/KarlssonChristoffer/styr-next/pull/4) from 24 December 2026.**
The window has passed a test with a real Styr server and a fake agent. A real agent has passed a separate test through the server.
We still need to show that the whole chain works in the installed Windows window and that work can be restored.

<a name="vad-underlaget-visar"></a>

## What the evidence shows

- **Automated checks.** [The run for #4](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51549502013)
  passed all five jobs, including the Windows package build. The logs show 47 passing server tests on each of Windows, Linux and macOS,
  plus 46 app tests. Three tests did not run on any system. They cover a real local agent, a missing remote program and a speed measurement.
  The build says nothing about installation on your computer.
- **The window in #4.** In Firefox, Chrome and WebKit, searching with Ctrl+K, the down arrow and Enter sent no answers to an open question.
  A deliberate one-time approval from the message box sent exactly one answer. That test used simulated server responses.
  A separate test with real HTTP, WebSocket, `styrd`, its own SQLite database and `fake_claude` restarted the server on a new port.
  After the next message, each browser showed one thread, two user messages and two replies. Both tests are described in #4
  and run separately from the GitHub jobs. Three local outbox tests failed once by exceeding their time limits and passed when rerun.
- **Real agent in [#3, `6e377c2c`](https://github.com/KarlssonChristoffer/styr-next/pull/3).** The server code is the same as in #4.
  On Windows, the agent remembered a word in the same test copy after a restart. The two complete replies took 3,654 and 3,786 ms.
  Four separate Windows tests with the fake agent first missed a short tool step under load. They then passed both
  a sequential and a parallel run. [All five jobs for #3 passed](https://github.com/KarlssonChristoffer/styr-next/actions/runs/51547716703).
- **SSH in #3.** At first, `claude` was missing in workshop. The error was visible, and the same message ID created no duplicate after a restart.
  After approved installation and sign-in, a real remote agent gave two correct replies with the same conversation ID across a server restart.
  A repeated message ID created only one entry. The first HTTP attempt failed while sending. The rerun used a 35-second
  time limit instead of 8. The cause is unknown.

The manual results above were reported in #3 and #4. They were not repeated during the document review.
`server/tests/ssh_live.rs` tests only the case where the program is missing. Do not run it against a signed-in work environment.

<a name="vad-som-återstår-för-målen-i-projectmd"></a>

## What remains for the goals in [PROJECT.md](PROJECT.md)

| Goal | Evidence at the base version | Still to show on Windows |
|---|---|---|
| Start a thread | Folder approval and replies in the browser test | Choose a folder and send through the installed window |
| See what is happening | Tool steps and states with the fake agent | Ten cold and ten warm starts. Measure visible confirmation and first text separately, following the project plan |
| Steer and stop | Queueing, steering, stopping and resuming in `server/tests/threads.rs` | Check the work itself after stopping. Test a forced stop separately if the agent does not respond within eight seconds |
| Questions and decisions | Simulated questions, denials with a reason and permission per thread. The window test in #4 approves once | A file change that is actually denied, the scope of the permission and a changed plan before it runs |
| See whose turn it is | Thread list and waiting time with sample data | Several real test threads at once and Windows notifications |
| Continue after a restart | The tests in #3 and #4. `server/tests/recovery.rs` reads test text and an image back from a copied, closed database | An open question, a Windows restart, an upgrade and restoring the whole test environment |
| From question to pull request | The server recognizes a PR address and its status | The whole flow in a separate test repo |
| SSH | A real remote agent through a test server in #3 | Decisions, stopping and connection loss from the Windows window |
| Dictation | No such feature at the base version | The whole flow |
| Another agent than Claude Code | None. Claude Code is the only engine | Decide how other agents are reached, then run a thread with one |

<a name="senare-utkast-som-inte-ingår-i-basen"></a>

## Changes after the base version

At `09c2ad22`, queued text can disappear if its move in the history is interrupted between removal and insertion.
A received message can also get stuck after a restart. See findings 1 and 2 in the [architecture review](architecture-review.md) (in Swedish).
Check these cases again on the version you plan to use for a full working day.

The pull requests below were closed when their changes were collected in [#22](https://github.com/KarlssonChristoffer/styr-next/pull/22). These historical results do not verify the combined version.

| Original pull request | What it covers |
|---|---|
| [#6](https://github.com/KarlssonChristoffer/styr-next/pull/6) and [#13](https://github.com/KarlssonChristoffer/styr-next/pull/13) | Read replies in the list, display of decisions and keyboard focus |
| [#9](https://github.com/KarlssonChristoffer/styr-next/pull/9) | Browser test of **Deny** keeping the draft and **Send** denying with a reason |
| [#10](https://github.com/KarlssonChristoffer/styr-next/pull/10) and [#14](https://github.com/KarlssonChristoffer/styr-next/pull/14) | Moving queued messages when a write fails and recovering messages stuck in **Sending** |
| [#11](https://github.com/KarlssonChristoffer/styr-next/pull/11) and [#12](https://github.com/KarlssonChristoffer/styr-next/pull/12) | Test of an unanswered question after a restart and handling of messages taken back when work stops |

<a name="prova-på-windows-utan-att-röra-riktiga-jobb"></a>

## Test on Windows without touching real work

<a name="förbered-en-separat-provmiljö"></a>

### Prepare a separate test environment

Use an already approved **virtual Windows machine** reserved for testing. It must have a reviewed test version
with a known commit ID, its own Windows profile and no real work, shared work folders or regular Styr data.
If you do not have that environment, mark the steps **not tested**. Do not install or upgrade anything to follow this page.

- Use a new empty Git folder with an empty initial commit and no connection to a real project.
  Choose another empty folder for each independent test. Stay in the same folder and thread when testing memory.
- Ask the person responsible for the test to confirm that the local listener is approved. Start only the test version, with `STYR_HOME` set to
  a new private data folder outside the project and `STYR_PORT` set to `0` so that Windows picks a free port on `127.0.0.1`.
  Use the same data folder when restarting, including after restarting the test machine. The variables must apply only to the test process.
  `STYR_HOME` separates server data. The window’s drafts and the agent’s sign-in also need the separate profile.
- Real tests use the Claude plan and need an approved sign-in in the test environment. Do not copy any keys or profiles.
  Setting `STYR_CLAUDE` to a fake agent blocks SSH. Count those results only as simulated.
- Stop if you see the wrong machine, unexpected threads or access outside the test folder. Do not change any network settings.
  Do not use the installer or a general quit command. The server keeps running when you close the window.

<a name="a-kontrollera-vem-som-bestämmer"></a>

### A. Check who decides

Select **Ask first** and **In this folder**. If an existing rule already allows an action and no question appears, the decision is **not tested**.
Do not change any permission rules to make a question appear.

If the agent asks to run a command, the **Deny** button reads **Deny command**.

| Step | Do this | Passes when |
|---|---|---|
| A1 | Choose a test folder you have not yet approved in **New thread**. | You can send only after selecting **Yes, trust this folder** for the correct folder. |
| A2 | Ask for only the file `no.txt` and select **Deny**. | The thread shows the denial and File Explorer shows that the file does not exist. |
| A3 | Ask for `yes1.txt`, select **Allow once**, then ask for `yes2.txt` in the same way. | The first file is created and the second needs a new decision. |
| A4 | If a suggested rule covers only the test files, select **Allow in this thread**. Try one more matching file, then a new thread. | The rule applies only in the first thread. The new thread asks again. Deny it there. |
| A5 | Select **Plan first** in a new thread. Ask for a test file, object to its name in the message box and approve only the changed plan. | Nothing is created before you select **Run plan**, and only the new name is used. |

<a name="b-styr-stoppa-och-fortsätt"></a>

### B. Steer, stop and continue

Ask the agent to run a single foreground command that writes one timestamp per second to a new test file for at most 90 seconds.
Check the path and time limit before allowing it once. Use different file names and let each run finish before the next.

1. Send *Also reply with the word pear* while the file grows. Check that the message is queued, work continues and the reply contains the word *pear*.
2. During the next run, select **Stop agent** after ten seconds. Check both that **You stopped the agent** appears and that the file stops growing
   before the time limit. Ask in the same thread what the agent did.
3. Ask the agent to remember *fikonbro*. Start a new run, close only the test window and reopen it after ten seconds.
   The file must have grown while the window was closed. The thread must appear once.
4. When the run has finished, restart only the virtual test machine. Open Styr with the same test data and ask for the word.
   Check that the agent replies *fikonbro* and that the history is still there.
5. Ask for a new file, `later.txt`. Leave the question unanswered and restart only the test machine again.
   The old decision must be closed, the file must not exist and the thread must show that work was interrupted.
   This tests a restart with an open question. Test restoring from a backup separately on copied test data.

<a name="c-ssh-och-leverans"></a>

### C. SSH and delivery

- Use only an isolated SSH test environment approved in advance and an empty test folder.
  Use only the read-only startup check in the [SSH guide](STYR-SSH.md#kontrollera-startvägen-i-workshop). First replace `workshop` with the SSH name of the approved test environment.
  Skip installation and sign-in changes. Never use an administrator account or tincan directly.
  Ask the agent to show the machine name, `pwd` and branch. Check the address, repeat A2 and B2, and inspect the files on the remote side.
  Test the memory word after restarting the local test machine.
- The connection loss test needs an environment that can cut **only the test’s SSH connection**. If you do not have one, skip this step.
  Leave the network and all other connections alone. Check that no new attempt starts automatically and that the work does not move to your computer.
  Open **Show error** if the summary says only that Claude Code closed. Check on the remote side whether the job is still running before you send again.
- Return to a local Git folder on Windows for the PR test. **Separate copy** is available only for local folders.
  Test the whole path to a draft PR only with explicit permission, in a separate private test repo with no deployment or connection to real services.
  Select **Separate copy**. Check that the draft shows the correct branch and change and that Styr shows the correct number and test status. Do not merge.

Record the step, commit, environment, **passed**, **failed** or **not tested**, and what you saw. Never include keys,
private conversations or full logs. Shut down the test environment only when no test jobs remain.
