//! SSH destinations are stored verbatim in cwd. Only the local SSH client reads connection settings.
use anyhow::{Result, ensure};
use std::process::Command;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Remote<'a> {
    host: &'a str,
    path: &'a str,
}

const MISSING_AGENT: &str = "styr-ssh-missing-claude";
const FORMAT: &str = "Ange ssh://namn/absolut/sökväg. Ange användare och port i SSH-inställningarna.";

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
    ensure!(parse(cwd)?.is_some() || std::path::Path::new(cwd).is_dir(), "Mappen finns inte: {cwd}");
    Ok(())
}

// OpenSSH sends a single string to the login shell. Quote each word, including model and resume id.
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

impl Remote<'_> {
    pub(crate) fn command(self, program: &str, args: &[&str]) -> Result<Command> {
        anyhow::ensure!(std::env::var_os("STYR_CLAUDE").is_none(), "SSH är avstängt när STYR_CLAUDE är satt för lokal körning.");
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
        let mut script = format!("cd {} || exit 125; export PATH=\"$HOME/.local/bin:$PATH\"; ", quote(self.path));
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

pub(crate) fn reason(code: Option<i32>, stderr: String) -> String {
    match code {
        Some(124) if stderr.lines().any(|line| line == MISSING_AGENT) => {
            "Fjärrdatorn hittar inte claude. Kontrollera att Claude Code är installerat för SSH-användaren i ~/.local/bin eller PATH."
                .into()
        }
        Some(125) => "Mappen på fjärrdatorn saknas eller kan inte öppnas. Kontrollera sökvägen.".into(),
        Some(126 | 127) => "Fjärrdatorn kunde inte köra Claude Code. Kontrollera installationen och körbehörigheten.".into(),
        Some(255) if stderr.contains("Host key verification failed") => {
            "SSH kunde inte verifiera datorns identitet. Kontrollera värdnyckeln i terminalen.".into()
        }
        Some(255) if stderr.contains("Permission denied") => {
            "SSH nekade inloggningen. Kontrollera användare och nyckel i SSH-inställningarna.".into()
        }
        Some(255) => {
            "SSH-anslutningen misslyckades eller bröts. Kontrollera om jobbet redan körs på fjärrdatorn innan du försöker igen.".into()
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
        assert!(script.starts_with(r"cd '/tmp/Åsa'\''s folder' || exit 125;"));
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
        assert!(reason(Some(125), String::new()).contains("folder"));
        assert!(reason(Some(127), String::new()).contains("Claude Code"));
        assert!(reason(Some(255), "Permission denied".into()).contains("SSH key"));
        assert!(reason(Some(255), "Host key verification failed".into()).contains("host key"));
        assert_eq!(reason(Some(1), "No conversation found".into()), "No conversation found");
    }

    #[test]
    fn quotes_each_word() {
        assert_eq!(quote("a'b $HOME"), "'a'\\''b $HOME'");
    }
}
