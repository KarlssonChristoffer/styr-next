//! SSH destinations are stored verbatim in cwd. Only the local SSH client reads connection settings.
use crate::claude::Why;
use anyhow::{Result, ensure};
use std::process::Command;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Remote<'a> {
    host: &'a str,
    path: &'a str,
}

const FORMAT: &str = "Use ssh://host/absolute/path. Set the user and port in your SSH settings.";

pub(crate) fn parse(cwd: &str) -> Result<Option<Remote<'_>>> {
    let Some(address) = cwd.strip_prefix("ssh://") else {
        ensure!(!cwd.trim_start().to_ascii_lowercase().starts_with("ssh:"), FORMAT);
        return Ok(None);
    };
    let (host, _) = address.split_once('/').ok_or_else(|| anyhow::anyhow!(FORMAT))?;
    ensure!(
        host.starts_with(|c: char| c.is_ascii_alphanumeric())
            && host.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            && !address.chars().any(char::is_control),
        FORMAT
    );
    Ok(Some(Remote { host, path: &address[host.len()..] }))
}

pub(crate) fn check_folder(cwd: &str) -> Result<()> {
    ensure!(parse(cwd)?.is_some() || std::path::Path::new(cwd).is_dir(), "Folder not found: {cwd}");
    Ok(())
}

// OpenSSH sends a single string to the login shell. Quote each word, including model and resume id.
pub(crate) fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

impl<'a> Remote<'a> {
    /// Starts Claude Code there. What comes back tells how that went.
    pub(crate) fn agent(self, args: &[&str]) -> Result<(Command, Launch)> {
        let launch = Launch(uuid::Uuid::new_v4().simple().to_string());
        Ok((self.shell("claude", args, Some(&launch))?, launch))
    }

    /// The host, and what its shell runs to carry on a conversation in a terminal. Without any double quote: the PowerShell that
    /// comes with Windows drops them on the way to a program.
    pub(crate) fn in_terminal(self, claude: &str) -> (&'a str, String) {
        let plain = |text: String| text.replace('"', "'$(printf '\\042')'");
        let (folder, claude) = (plain(quote(self.path)), plain(claude.into()));
        (self.host, format!("cd {folder} && PATH=$HOME/.local/bin:$PATH && exec {claude}"))
    }

    pub(crate) fn command(self, program: &str, args: &[&str]) -> Result<Command> {
        self.shell(program, args, None)
    }

    fn shell(self, program: &str, args: &[&str], launch: Option<&Launch>) -> Result<Command> {
        anyhow::ensure!(std::env::var_os("STYR_CLAUDE").is_none(), "SSH is disabled when STYR_CLAUDE is set for local use.");
        let mut ssh = Command::new("ssh");
        ssh.args([
            "-T",
            "-S",
            "none",
            "-oBatchMode=yes",
            "-oStrictHostKeyChecking=yes",
            "-oClearAllForwardings=yes",
            "-oForwardAgent=no",
            "-oForwardX11=no",
            "-oConnectTimeout=10",
            "-oServerAliveInterval=15",
            "-oServerAliveCountMax=2",
            "--",
            self.host,
        ]);
        let folder = quote(self.path);
        let path = "export PATH=\"$HOME/.local/bin:$PATH\"; ";
        // `exec` puts the agent in the place of this shell, so what is written here is gone when it runs. Keep the words out of its
        // arguments and environment.
        let mut script = match launch {
            Some(launch) => {
                let [no_folder, no_agent] = [launch.word(Missing::Folder), launch.word(Missing::Agent)];
                format!(
                    "cd {folder} || {{ echo {no_folder} >&2; exit 125; }}; {path}\
                     command -v {program} >/dev/null || {{ echo {no_agent} >&2; exit 124; }}; "
                )
            }
            None => format!("cd {folder} || exit 125; {path}"),
        };
        script.push_str("exec ");
        script.push_str(&quote(program));
        for arg in args {
            script.push(' ');
            script.push_str(&quote(arg));
        }
        ssh.arg(script);
        Ok(ssh)
    }
}

/// One start of an agent. Its secret is in Styr's own command over there and nowhere else, so no agent can write it by knowing this file
/// or an earlier start.
pub(crate) struct Launch(String);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Missing {
    Folder,
    Agent,
}

impl Launch {
    fn word(&self, what: Missing) -> String {
        format!("styr-ssh-missing-{}-{}", if what == Missing::Folder { "folder" } else { "claude" }, self.0)
    }

    /// What Styr's own command ended for, before the agent. It says so last, with a code of its own.
    fn missing(&self, code: Option<i32>, stderr: &str) -> Option<Missing> {
        let what = match code? {
            124 => Missing::Agent,
            125 => Missing::Folder,
            _ => return None,
        };
        (stderr.lines().last() == Some(&self.word(what))).then_some(what)
    }

    /// Whether the end of `ssh` proves that no agent started, so that none has read a message. That takes the word of this start, and
    /// nothing `heard` from an agent. What `ssh` says about not getting in proves nothing, since any program there can write the same,
    /// and 255 is also how a connection is lost after the work.
    pub(crate) fn never_started(&self, code: Option<i32>, stderr: &str, heard: bool) -> bool {
        !heard && self.missing(code, stderr).is_some()
    }

    pub(crate) fn reason(&self, code: Option<i32>, stderr: &str) -> Why {
        match self.missing(code, stderr) {
            Some(Missing::Agent) => Why::Known(NO_AGENT),
            Some(Missing::Folder) => Why::Known(NO_FOLDER),
            None => reason(code, stderr),
        }
    }
}

const NO_AGENT: &str = "The remote computer cannot find claude. Check that the SSH user has Claude Code in ~/.local/bin or on PATH.";
const NO_FOLDER: &str = "The remote folder is missing or cannot be opened. Check the path.";
const CANNOT_RUN: &str = "The remote computer could not run Claude Code. Check the installation and file permissions.";
const HOST_KEY: &str = "SSH could not verify the remote computer. Check the host key in your terminal, and whether the job is already \
                        running there.";
const DENIED: &str = "SSH denied access. Check the username and SSH key in your settings, and whether the job is already running there.";
const LOST: &str = "SSH failed or disconnected. Check whether the job is already running on the remote computer before you try again.";

/// Every reason of Styr's own for how `ssh` ended.
pub(crate) const REASONS: [&str; 6] = [NO_AGENT, NO_FOLDER, CANNOT_RUN, HOST_KEY, DENIED, LOST];

fn reason(code: Option<i32>, stderr: &str) -> Why {
    match code {
        Some(126 | 127) => Why::Known(CANNOT_RUN),
        Some(255) if stderr.contains("Host key verification failed") => Why::Known(HOST_KEY),
        Some(255) if stderr.contains("Permission denied") => Why::Known(DENIED),
        Some(255) => Why::Known(LOST),
        _ => Why::of(stderr),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_host_and_absolute_path() -> Result<()> {
        assert!(parse("C:/dev/project")?.is_none());
        assert_eq!(parse("ssh://dev-box/tmp/My folder")?.expect("remote").path, "/tmp/My folder");
        for bad in [
            "ssh://",
            "ssh:///tmp",
            "ssh://dev",
            "ssh://-v/tmp",
            "ssh://user@host/tmp",
            "ssh://dev:22/tmp",
            "ssh://dev x/tmp",
            "ssh://dev/\ntmp",
            "SSH://dev/tmp",
            "ssh:/tmp",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        Ok(())
    }

    #[test]
    fn ssh_keeps_arguments_literal_and_uses_its_own_connection() -> Result<()> {
        let target = parse("ssh://dev-box/tmp/Åsa's folder")?.expect("remote");
        let (ssh, launch) = target.agent(&["--model", "a'b", "--resume", "$HOME; echo x"])?;
        assert_eq!(ssh.get_program(), "ssh");
        assert!(ssh.get_current_dir().is_none());
        let args: Vec<_> = ssh.get_args().map(|a| a.to_string_lossy()).collect();
        for option in ["-oBatchMode=yes", "-oStrictHostKeyChecking=yes", "-oClearAllForwardings=yes", "-oForwardAgent=no"] {
            assert!(args.iter().any(|a| a == option));
        }
        assert!(args.windows(2).any(|a| a == ["-S", "none"]));
        assert_eq!(&args[args.len() - 3..args.len() - 1], ["--", "dev-box"]);
        let script = args.last().expect("shell command");
        assert!(script.starts_with(r"cd '/tmp/Åsa'\''s folder' || {"));
        assert!(script.contains("command -v claude") && script.contains(&launch.word(Missing::Agent)));
        let git = target.command("git", &["status"])?;
        let git = git.get_args().last().expect("script").to_string_lossy();
        assert!(!git.contains("claude") && git.starts_with(r"cd '/tmp/Åsa'\''s folder' || exit 125;"));
        assert!(script.ends_with(r"exec 'claude' '--model' 'a'\''b' '--resume' '$HOME; echo x'"));
        Ok(())
    }

    #[test]
    fn failures_explain_what_to_check() {
        let launch = Launch("this".into());
        let told = |code: i32, stderr: &str| launch.reason(Some(code), stderr).told(Some(code));
        assert!(told(124, &launch.word(Missing::Agent)).contains("cannot find claude"));
        assert!(told(125, &launch.word(Missing::Folder)).contains("folder"));
        assert!(told(255, "").contains("already running"));
        assert!(told(127, "").contains("Claude Code"));
        assert!(told(255, "Permission denied").contains("SSH key"));
        assert!(told(255, "Host key verification failed").contains("host key"));
        assert!(told(1, "No conversation found").contains("conversation"));
        for code in [1, 124, 125, 255] {
            assert!(!told(code, "from a wrapper").contains("wrapper"), "words that are not Styr's own are told");
        }
    }

    #[test]
    fn only_the_word_of_this_start_proves_that_no_agent_started() {
        let (launch, earlier) = (Launch("this".into()), Launch("earlier".into()));
        for (code, what) in [(124, Missing::Agent), (125, Missing::Folder)] {
            let own = launch.word(what);
            assert!(launch.never_started(Some(code), &own, false));
            assert!(launch.never_started(Some(code), &format!("sh: something about it\n{own}"), false));
            assert!(!launch.never_started(Some(code), &own, true), "an agent was heard");
            assert!(!launch.never_started(Some(code), &format!("{own}\nmore"), false), "something went on after it");
            assert!([None, Some(0), Some(1), Some(249 - code), Some(255)].iter().all(|&other| !launch.never_started(other, &own, false)));
        }
        for words in [
            "",
            "ssh: connect to host dev-box port 22: Connection refused",
            "ssh: Could not resolve hostname dev-box: Name or service not known",
            "dev@dev-box: Permission denied (publickey).",
            "Host key verification failed.",
            &earlier.word(Missing::Agent),
            &earlier.word(Missing::Folder),
        ] {
            let codes = [None, Some(1), Some(124), Some(125), Some(127), Some(255)];
            assert!(codes.iter().all(|&code| !launch.never_started(code, words, false)), "{words}");
        }
    }

    /// Whoever has seen this file can write a fixed word and end with its code after the work is done.
    #[test]
    fn words_known_beforehand_prove_nothing() {
        let launch = Launch("this".into());
        for (code, word) in [(124, "styr-ssh-missing-claude"), (125, "styr-ssh-missing-folder")] {
            assert!(!launch.never_started(Some(code), word, false), "{word} with {code}");
            assert_eq!(launch.reason(Some(code), word), Why::Unknown, "the user is not told what nobody knows");
        }
    }

    #[test]
    fn every_launch_has_words_of_its_own() -> Result<()> {
        let script = || -> Result<String> {
            let (ssh, launch) = parse("ssh://dev-box/tmp/x")?.expect("remote").agent(&[])?;
            let script = ssh.get_args().last().expect("script").to_string_lossy().to_string();
            assert!(script.contains(&launch.word(Missing::Folder)) && script.contains(&launch.word(Missing::Agent)));
            assert!(!script.split("exec ").last().expect("the agent").contains(&launch.0));
            Ok(script)
        };
        assert_ne!(script()?, script()?);
        Ok(())
    }

    /// The command as a shell there runs it, first with an agent and then without one and without the folder.
    #[cfg(unix)]
    #[test]
    fn the_word_of_a_start_is_written_only_without_an_agent_and_kept_from_one() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let (folder, agent) = (dir.path().join("Åsa's project"), dir.path().join(".local/bin/claude"));
        std::fs::create_dir_all(&folder)?;
        std::fs::create_dir_all(agent.parent().expect("a folder"))?;
        // Says all it can find about how it was started, and ends as if it had not been.
        let nosy = "#!/bin/sh\nset >&2; env >&2; ps -o command= -p $$ -p $PPID >&2; echo \"$0 $*\" >&2; exit \"$2\"\n";
        std::fs::write(&agent, nosy)?;
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755))?;
        let address = format!("ssh://dev-box{}", folder.display());
        let run = |code: &str| -> Result<(Launch, Option<i32>, String)> {
            let (ssh, launch) = parse(&address)?.expect("remote").agent(&["--code", code])?;
            let mut shell = Command::new("/bin/sh");
            shell.arg("-c").arg(ssh.get_args().last().expect("script"));
            let out = shell.env_clear().env("HOME", dir.path()).env("PATH", "/usr/bin:/bin").output()?;
            Ok((launch, out.status.code(), String::from_utf8_lossy(&out.stderr).into()))
        };
        for code in [124, 125] {
            let (launch, ended, said) = run(&code.to_string())?;
            assert_eq!(ended, Some(code), "{said}");
            assert!(said.contains(&format!("--code {code}")) && said.contains("HOME="), "{said}");
            assert!(!said.contains(&launch.0), "the agent can see the word of its start");
            assert!(!launch.never_started(ended, &said, false));
        }
        std::fs::remove_file(&agent)?;
        let (launch, ended, said) = run("0")?;
        assert_eq!(launch.missing(ended, &said), Some(Missing::Agent), "{said}");
        std::fs::remove_dir(&folder)?;
        let (launch, ended, said) = run("0")?;
        assert_eq!(launch.missing(ended, &said), Some(Missing::Folder), "{said}");
        Ok(())
    }

    #[test]
    fn quotes_each_word() {
        assert_eq!(quote("a'b $HOME"), "'a'\\''b $HOME'");
    }
}
