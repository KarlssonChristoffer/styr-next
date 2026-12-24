//! The words that carry on a conversation in a terminal. Styr never runs them itself.
use anyhow::{Result, ensure};
use serde::Serialize;

#[derive(Serialize, Debug)]
pub struct Command {
    pub shell: &'static str,
    pub command: String,
}

/// One for each kind of shell, the most likely on this computer first.
pub fn commands(cwd: &str, session: &str) -> Result<Vec<Command>> {
    // Inside quotes these are safe to a shell, but a terminal can act on them as they are pasted.
    ensure!(
        !cwd.chars().chain(session.chars()).any(char::is_control),
        "The name of this folder has characters that cannot be pasted safely in a terminal."
    );
    let (unix, power) = match crate::ssh::parse(cwd)? {
        Some(remote) => {
            let (host, script) = remote.in_terminal(session);
            (format!("ssh -t {host} {}", crate::ssh::quote(&script)), format!("ssh -t {host} {}", power_quote(&script)))
        }
        None => (
            format!("cd {} && claude --resume {}", crate::ssh::quote(cwd), crate::ssh::quote(session)),
            // The PowerShell that comes with Windows has no &&.
            format!("Set-Location -LiteralPath {}; if ($?) {{ claude --resume {} }}", power_quote(cwd), power_quote(session)),
        ),
    };
    let mut both = vec![Command { shell: "Bash or Zsh", command: unix }, Command { shell: "PowerShell", command: power }];
    if cfg!(windows) {
        both.reverse();
    }
    Ok(both)
}

/// PowerShell also ends a string at the curly marks, and takes any of them twice for one.
fn power_quote(word: &str) -> String {
    let mut quoted = String::from("'");
    for c in word.chars() {
        if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
            quoted.push(c);
        }
        quoted.push(c);
    }
    quoted + "'"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn both(cwd: &str) -> (String, String) {
        let all = commands(cwd, "11111111-1111-4111-8111-111111111111").expect("commands");
        let of = |shell: &str| all.iter().find(|c| c.shell == shell).expect("a shell").command.clone();
        (of("Bash or Zsh"), of("PowerShell"))
    }

    #[test]
    fn each_shell_gets_its_own_quotes() {
        let (unix, power) = both("/home/åsa/it's $HOME");
        assert_eq!(unix, r"cd '/home/åsa/it'\''s $HOME' && claude --resume '11111111-1111-4111-8111-111111111111'");
        assert!(power.starts_with("Set-Location -LiteralPath '/home/åsa/it''s $HOME'; if ($?) { claude --resume '1111"));
        let (_, power) = both(r"C:\Users\Åsa Öberg\it’s ‘x‚ ‛y");
        assert!(power.starts_with(r"Set-Location -LiteralPath 'C:\Users\Åsa Öberg\it’’s ‘‘x‚‚ ‛‛y'; "), "{power}");
    }

    #[test]
    fn nothing_that_a_terminal_acts_on_is_copied() {
        for bad in ["/tmp/a\nrm -rf x", "/tmp/\u{1b}[201~x", "ssh://box/tmp/\rx", "/tmp/\u{9b}x"] {
            assert!(commands(bad, "x").is_err());
        }
    }

    #[test]
    fn a_remote_command_is_quoted_for_both_computers() {
        let (unix, power) = both("ssh://dev-box/tmp/Åsa's \"x\"");
        assert!(unix.starts_with("ssh -t dev-box 'cd "), "{unix}");
        assert!(power.starts_with("ssh -t dev-box 'cd "), "{power}");
        // The PowerShell that comes with Windows loses these on the way to a program.
        assert!(!unix.contains('"') && !power.contains('"'));
    }

    /// As a real shell reads them, with a program in the place of `claude` and one in the place of `ssh`.
    #[cfg(unix)]
    #[test]
    fn a_shell_ends_up_in_the_right_folder() -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir()?;
        let bin = dir.path().join(".local/bin");
        std::fs::create_dir_all(&bin)?;
        // ssh hands its last words to a shell over there.
        for (name, script) in [("claude", "#!/bin/sh\npwd; echo \"$@\"\n"), ("ssh", "#!/bin/sh\n[ $# = 3 ] && exec /bin/sh -c \"$3\"\n")] {
            std::fs::write(bin.join(name), script)?;
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755))?;
        }
        for odd in ["Åsa's \"best\" project", "a  b", "$(touch x)`touch y`", "back\\slash", "-rf", "*", "😀; exit 1"] {
            let folder = dir.path().canonicalize()?.join(odd);
            std::fs::create_dir(&folder)?;
            for cwd in [folder.display().to_string(), format!("ssh://box{}", folder.display())] {
                let mut shell = std::process::Command::new("/bin/sh");
                shell.arg("-c").arg(both(&cwd).0).env_clear().env("HOME", dir.path());
                let out = shell.env("PATH", format!("{}:/usr/bin:/bin", bin.display())).output()?;
                let said = String::from_utf8_lossy(&out.stdout);
                assert_eq!(said, format!("{}\n--resume 11111111-1111-4111-8111-111111111111\n", folder.display()), "{cwd}");
            }
        }
        Ok(())
    }
}
