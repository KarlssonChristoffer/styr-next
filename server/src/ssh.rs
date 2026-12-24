//! SSH destinations are stored verbatim in cwd. Only the local SSH client reads connection settings.
use anyhow::{Result, ensure};
use std::process::Command;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Remote<'a> {
    host: &'a str,
    path: &'a str,
}

const MISSING_AGENT: &str = "styr-ssh-missing-claude";
const MISSING_FOLDER: &str = "styr-ssh-missing-folder";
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
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

impl Remote<'_> {
    pub(crate) fn command(self, program: &str, args: &[&str]) -> Result<Command> {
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
        let mut script =
            format!("cd {} || {{ echo {MISSING_FOLDER} >&2; exit 125; }}; export PATH=\"$HOME/.local/bin:$PATH\"; ", quote(self.path));
        if program == "claude" {
            script.push_str(&format!("command -v claude >/dev/null || {{ echo {MISSING_AGENT} >&2; exit 124; }}; "));
        }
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

/// Whether the end of `ssh` proves that no agent started, so that none has read a message. Only Styr's own command over there can say
/// so, before it starts one: with its own word last, its own code, and nothing `heard` from an agent. What `ssh` says about not getting
/// in proves nothing, since any program there can write the same words, and 255 is also how a connection is lost after the work.
pub(crate) fn never_started(code: Option<i32>, stderr: &str, heard: bool) -> bool {
    let last = stderr.lines().last().unwrap_or_default();
    !heard && matches!((code, last), (Some(124), MISSING_AGENT) | (Some(125), MISSING_FOLDER))
}

pub(crate) fn reason(code: Option<i32>, stderr: String) -> String {
    match code {
        Some(124) if stderr.lines().any(|line| line == MISSING_AGENT) => {
            "The remote computer cannot find claude. Check that the SSH user has Claude Code in ~/.local/bin or on PATH.".into()
        }
        Some(125) if stderr.lines().any(|line| line == MISSING_FOLDER) => {
            "The remote folder is missing or cannot be opened. Check the path.".into()
        }
        Some(126 | 127) => "The remote computer could not run Claude Code. Check the installation and file permissions.".into(),
        Some(255) if stderr.contains("Host key verification failed") => {
            "SSH could not verify the remote computer. Check the host key in your terminal, and whether the job is already running there."
                .into()
        }
        Some(255) if stderr.contains("Permission denied") => {
            "SSH denied access. Check the username and SSH key in your settings, and whether the job is already running there.".into()
        }
        Some(255) => {
            "SSH failed or disconnected. Check whether the job is already running on the remote computer before you try again.".into()
        }
        _ => stderr,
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
        let ssh = target.command("claude", &["--model", "a'b", "--resume", "$HOME; echo x"])?;
        assert_eq!(ssh.get_program(), "ssh");
        assert!(ssh.get_current_dir().is_none());
        let args: Vec<_> = ssh.get_args().map(|a| a.to_string_lossy()).collect();
        for option in ["-oBatchMode=yes", "-oStrictHostKeyChecking=yes", "-oClearAllForwardings=yes", "-oForwardAgent=no"] {
            assert!(args.iter().any(|a| a == option));
        }
        assert!(args.windows(2).any(|a| a == ["-S", "none"]));
        assert_eq!(&args[args.len() - 3..args.len() - 1], ["--", "dev-box"]);
        let script = args.last().expect("shell command");
        assert!(script.starts_with(r"cd '/tmp/Åsa'\''s folder' || { echo styr-ssh-missing-folder >&2; exit 125; };"));
        assert!(script.contains("command -v claude") && script.contains(MISSING_AGENT));
        let git = target.command("git", &["status"])?;
        assert!(!git.get_args().last().expect("script").to_string_lossy().contains("claude"));
        assert!(script.ends_with(r"exec 'claude' '--model' 'a'\''b' '--resume' '$HOME; echo x'"));
        Ok(())
    }

    #[test]
    fn failures_explain_what_to_check() {
        assert_eq!(reason(Some(124), "timeout".into()), "timeout");
        assert!(reason(Some(124), MISSING_AGENT.into()).contains("cannot find claude"));
        assert!(reason(Some(255), String::new()).contains("already running"));
        assert!(reason(Some(125), MISSING_FOLDER.into()).contains("folder"));
        assert_eq!(reason(Some(125), "from a wrapper".into()), "from a wrapper");
        assert!(reason(Some(127), String::new()).contains("Claude Code"));
        assert!(reason(Some(255), "Permission denied".into()).contains("SSH key"));
        assert!(reason(Some(255), "Host key verification failed".into()).contains("host key"));
        assert_eq!(reason(Some(1), "No conversation found".into()), "No conversation found");
    }

    #[test]
    fn only_styrs_own_command_proves_that_no_agent_started() {
        assert!(never_started(Some(124), MISSING_AGENT, false));
        assert!(never_started(Some(125), &format!("sh: cd: no such folder\n{MISSING_FOLDER}"), false));
        for own in [MISSING_AGENT, MISSING_FOLDER] {
            assert!(!never_started(Some(124), own, true) && !never_started(Some(125), own, true), "an agent was heard");
            assert!([None, Some(0), Some(1), Some(255)].iter().all(|&code| !never_started(code, own, false)));
        }
        assert!(!never_started(Some(124), MISSING_FOLDER, false) && !never_started(Some(125), MISSING_AGENT, false));
        for words in [
            "",
            "ssh: connect to host dev-box port 22: Connection refused",
            "ssh: Could not resolve hostname dev-box: Name or service not known",
            "dev@dev-box: Permission denied (publickey).",
            "Host key verification failed.",
        ] {
            assert!([None, Some(1), Some(124), Some(125), Some(127), Some(255)].iter().all(|&code| !never_started(code, words, false)));
        }
    }

    /// Whoever has seen one launch, or this file, can write a fixed word and end with its code after the work is done.
    #[test]
    fn words_known_beforehand_prove_nothing() {
        for (code, word) in [(124, "styr-ssh-missing-claude"), (125, "styr-ssh-missing-folder")] {
            assert!(!never_started(Some(code), word, false), "{word} with {code}");
        }
    }

    #[test]
    fn every_launch_has_words_of_its_own() -> Result<()> {
        let script = || -> Result<String> {
            let ssh = parse("ssh://dev-box/tmp/x")?.expect("remote").command("claude", &[])?;
            Ok(ssh.get_args().last().expect("script").to_string_lossy().into())
        };
        assert_ne!(script()?, script()?);
        Ok(())
    }

    #[test]
    fn quotes_each_word() {
        assert_eq!(quote("a'b $HOME"), "'a'\\''b $HOME'");
    }
}
