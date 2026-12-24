# Change how Styr looks
<!-- för: Christoffer -->
<!-- covers: tools/gui.mjs, tools/gui/, app/src/ -->

You say what you want to be different. An agent changes it, and you see it in your browser the moment it is saved.
Nothing is built or installed, and your own Styr and its threads are not touched.

## Start a change

1. Start a new agent thread **on the computer you sit at**, in the Styr project. One thread for each thing you want to change.
2. Paste [the first text](#text-for-the-thread-that-makes-the-change) and write your wish at the end.
3. Open the address you get. It only works on that computer, and until the thread stops it.
4. Say what you think, look again, and go on until you are happy.
5. Say **I’m happy with it**. Then paste [the second text](#text-for-the-thread-that-checks-it) in another new thread.
   That one can also run in the cloud, where the browser it needs is already there.

At the top of the page you choose an example: a question, a permission, an error, many threads and so on. ‹ and › step through them.
You can also choose how wide the window is, and dark or light once Styr has light colours. You can click and write as usual. A pretend agent
answers, so it costs nothing and changes nothing. **Reload** starts the window again. The examples are as new each time the command starts.

An open thread, your place in it and what you have written stay when something changes. An open menu closes, and answers you were
about to give may have to be chosen again.

The first start on a computer builds the server, which takes a few minutes. After that it takes seconds.

## Text for the thread that makes the change

```text
You change how Styr's window looks and feels. I'm a systems developer, so be technical: say which component, state and styles you change,
and why. Show the diff when it helps.

Fetch from origin. Start from the first of these that has tools/gui.mjs: a branch named at the end of this text, origin/main,
origin/codex/styr-english-38a0, origin/claude/gui-workshop. Say which one and its commit. Make a new branch and a worktree of its own from
it, and read AGENTS.md and docs/GUI.md there. Run "node tools/gui.mjs" there in the background, before you change anything, and give me
the whole address it prints. That key only opens example data. Leave it running until I say that I'm done, then stop it with Ctrl+C or by
ending that task.

Change one thing at a time in app/src. I see it as soon as you save. Tell me which example to look at, and check the narrow window
and the other examples it affects. Take colours from app/src/app.css. Keep the names of buttons and CSS classes, since tests find them
that way. If one must change, tell me and change the tests that use it without making them check less.

You may not change anything outside app/src. If my wish needs the server, a route, the message format, what is stored or a new package,
stop and write a short note that I can give to the coordinator. The same goes for who may allow what, and for how drafts and messages are
kept.

When I'm happy, run "npm run check" and "npm test" in app, commit and push your branch. No pull request. End with the branch, the commit it
started from, its last commit, the files you changed and what I should look at.

What I want:
```

## Text for the thread that checks it

```text
Check a finished change to how Styr's window looks. You did not make it, and you don't fix it. I'm a systems developer, so
point to file and line and be technical.

Read AGENTS.md and docs/GUI.md. Fetch the branch and make a worktree of its own at its last commit. Read the whole difference from the
commit it started from. Then run "node tools/gui.mjs check --before <the commit it started from>".

It tries sending, stopping, questions, permissions, plans, drafts, a lost connection and a restart in the real window, with a real server and
a pretend agent. It also takes pictures before and after. It names the pictures that differ. Open those yourself, wide and narrow,
and look for anything that changed without being asked for. Pictures don't show animations: read those in the diff.

Say no if anything fails, if a test checks less than before, if something outside app/src has changed, or if a permission is less clear than
it was. Never change a test to make it pass.

End with yes or no, what you saw, the exact commit you checked, the exit code and where the pictures are. Send me the ones that
changed, before and after, so I can compare them.

The branch, and the commit it started from:
```

## What needs the coordinator

| The thread may change by itself | Goes to the coordinator |
| --- | --- |
| Colours, sizes, spacing and movement | The server and what it stores |
| Words, symbols and order in the window | Routes and the format of messages |
| How something is shown in `app/src` | New packages, the installer and the Windows program |
| | What a permission means, and how drafts and messages are kept |

## Bring several changes together

- Two changes to the same part of the window go one after the other. Otherwise they can run at the same time, each in its own folder.
- Each thread pushes only its own branch. Nobody pushes to another thread's branch, and nothing goes to `main` this way.
- The coordinator merges the checked branches into one new branch, one at a time, and runs the check after each.
- If two changes collide, the coordinator stops there. The thread behind the later change brings the shared branch into its own and
  solves it, you look again, and it is checked again. Neither is overwritten.
- Last, the coordinator runs `node tools/gui.mjs check --all` on Linux or a Mac, you look at everything together, and it becomes one pull request that you say
  yes to.

## If it does not start

The message says what is missing: Node 22.12, Rust, or on Windows the Visual Studio C++ Build Tools. Run the same command again afterwards.
Checking also needs Playwright, outside this project, and Chrome or Edge. If the terminal was closed the hard way, the next start cleans up after it.
