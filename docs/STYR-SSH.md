<!-- för: Christoffer -->
# Work on another machine over SSH
<!-- covers: server/src/ssh.rs, server/src/claude.rs, server/src/threads.rs, server/src/api.rs, server/tests/ssh.rs, server/tests/ssh_disconnect.rs, server/tests/ssh_live.rs -->
<a name="en-tråd-på-en-annan-dator"></a>

When you start a thread, open the folder menu, select **SSH folder** and enter a folder such as `ssh://build/home/dev/project`. Use a host name your usual SSH client knows, such as `build`. Set the user name, port and key in your SSH configuration. Enter the full path, including any spaces. You can pick the folder again from the recent list.

- Choose a machine you trust. It receives everything you send in the chat, including images.
- SSH must already recognize the host key and sign in without prompting. Verify the host key separately the first time. Styr disables SSH agent and port forwarding.
- The remote machine needs a shell that understands standard Unix commands. Sign in to Claude Code there and make sure SSH can run `claude`. Styr searches `~/.local/bin` first, then the existing `PATH`. Avoid hosts that require a different startup command.
- Files on the remote machine cannot be opened in the window yet.
- Files, the Git branch and Claude’s conversation stay on the remote machine. Styr stores the thread history locally. Keep using the same SSH name for the same machine. After a restart, the next message uses the same conversation ID.
- If the connection drops, Styr does not reconnect by itself. Your next message, or sending an earlier one again, does. Messages the agent did not confirm reading are marked **Delivery uncertain**, because it may have read them anyway. Check what ran, then choose **Review retry** and **Send again anyway**. This also applies when SSH reports a refused connection or sign-in, because Styr cannot tell who wrote that. **Send now** remains when the remote folder or Claude Code is missing. If you answered a question after the turn was done and the connection or Styr then ended, the thread says that your answer may be lost. Styr does not send it again. A forced stop closes SSH and may leave remote programs running.
- To go on in a terminal, choose **Continue in a terminal** in the thread. The command signs in with your own SSH settings. Styr cannot see whether the conversation is still open there, so close it before you write in Styr again.

<a name="prova"></a>

## Test a remote thread

Use an empty test folder on the remote machine. Ask the agent to show its working folder and remember a word. Restart Styr, open the same thread and ask for the word. Then start a new thread with a folder that does not exist. You should see a remote folder error. No local work should start.

<a name="fjärrkörning-i-den-här-miljön"></a>

## Remote work in this environment

Setting `STYR_CLAUDE` blocks all SSH use in Styr, including file suggestions. This keeps the test agent local. Typing in the message box does not start a remote agent. In normal use, file suggestions triggered by `@` can read file names over SSH.

Use a workspace where the startup command works. The tincan host requires a separate script, so never select it directly in Styr. Never use the admin account for Styr. Submit admin tasks to Countersign and consider them separately in review.

SSH approval applies only to the exact address. Trusting a local folder, another machine or a parent folder on the remote machine does not grant access. Keep approved SSH names pointing to the same machines. For an older thread without approval, select the same address in **New thread**, approve it and return to the original thread. **Separate copy** is available only for local folders.

<a name="kontrollera-startvägen-i-workshop"></a>

## Check how Styr finds Claude Code in workshop

Styr uses the same account and search path for new and resumed conversations. Run this in Bash to check the version, sign-in status and devkit links without starting a conversation.

```sh
ssh -T -S none -oBatchMode=yes -oStrictHostKeyChecking=yes -oClearAllForwardings=yes -oForwardAgent=no -oForwardX11=no workshop '
  export PATH="$HOME/.local/bin:$PATH"
  command -v check && "$HOME/devkit/install.sh" check &&
  command -v claude && claude --version && claude auth status >/dev/null
'
```

If devkit passes but the shell cannot find `claude`, check that the SSH user has a working Claude Code installation. The Claude app can replace its private files during updates. Never link to those files. Updating homelab on the host does not automatically update workshop.

**Review before installing.** If you need to install Claude Code, use the [standard Linux installer](https://code.claude.com/docs/en/setup) as a regular user in workshop. The following commands download the installer to a temporary file and open it for review. The prompt asks whether to install Claude Code for this user. Type `yes` only if you approve the change to your account.

```bash
(
  set -eu
  installer=$(mktemp)
  trap 'rm -f -- "$installer"' EXIT
  curl -fsSL https://claude.ai/install.sh -o "$installer"
  less "$installer"
  read -r -p 'Install Claude Code for this user? Type yes: ' answer
  [ "$answer" = yes ] && bash "$installer"
)
```

Repeat the search path check after installation. If you need to sign in, run `claude auth login` in workshop. Never copy keys from the host.

<a name="prova-utan-att-röra-ett-pågående-jobb"></a>

## Test without disturbing active work

Create an empty Git project in workshop. Use only the path this command prints for the test.

```sh
d=$(mktemp -d) && cd "$d" && git init -q -b main &&
  git -c user.name=Trial -c user.email=trial@example.invalid commit -q --allow-empty -m Start &&
  git switch -q -c ssh-probe && pwd
```

- **If Claude Code is missing**, set `STYR_TEST_SSH` to the full SSH address of the test folder and run `cargo test --locked -p styrd --test ssh_live -- --ignored`. This test approves the address in a temporary database and sends a prompt. **It can cost money if Claude Code is present.** After a restart and a retry with the same message ID, expect one failed attempt and one unsent message.
- **Once Styr can find Claude Code**, ask the agent to show the output of `pwd` and `git branch --show-current`, explain the devkit rule for adding dependencies and report the result of `check`. Confirm that the folder is the test folder and the branch is `ssh-probe`. Try the [word test](#prova). Then ask the agent to wait, select **Stop agent** and continue in the same thread.
- **If SSH disconnects**, the work may already have started. Check the test folder and any remaining processes before resending. A new message gets a new ID. Styr cannot guarantee that an external command runs only once. Styr never switches to a local agent when SSH fails.
