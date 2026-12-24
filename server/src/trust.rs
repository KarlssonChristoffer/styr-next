//! Which folders an agent may start in. A folder can hold settings of its own that run programs as soon as Claude Code
//! starts there, and Claude Code asks about that only in a terminal. So Styr asks: once per folder, for those Claude Code
//! has not already been told to trust.
use serde_json::Value;
use std::path::Path;

/// One way to write a folder, whatever slashes, letters or links led to it.
pub fn name(folder: &str) -> Option<String> {
    let real = std::fs::canonicalize(folder).ok()?;
    let real = real.to_str()?;
    // Windows writes a share as \\?\UNC\server\share.
    let real = real.strip_prefix(r"\\?\UNC\").map(|r| format!(r"\\{r}")).unwrap_or_else(|| real.trim_start_matches(r"\\?\").into());
    Some(plain(&real))
}

fn plain(path: &str) -> String {
    let path = if cfg!(windows) { path.replace('\\', "/").to_lowercase() } else { path.into() };
    if path.len() > 1 { path.trim_end_matches('/').into() } else { path }
}

/// Folders the user has said yes to in Claude Code itself.
pub fn by_claude() -> Vec<String> {
    let known = std::env::home_dir().and_then(|h| std::fs::read(h.join(".claude.json")).ok());
    let known: Value = known.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let yes = known["projects"].as_object().into_iter().flatten().filter(|(_, about)| about["hasTrustDialogAccepted"] == true);
    yes.map(|(path, _)| plain(path)).collect()
}

/// A yes counts for what is inside the folder too, as it does in Claude Code.
pub fn covers(trusted: &[String], folder: &str) -> bool {
    Path::new(folder).ancestors().any(|a| trusted.iter().any(|t| Path::new(t) == a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_yes_counts_inside_the_folder_and_nowhere_else() {
        let yes = ["/dev/styr".to_string()];
        assert!(covers(&yes, "/dev/styr"));
        assert!(covers(&yes, "/dev/styr/app"));
        assert!(!covers(&yes, "/dev/styrx"));
        assert!(!covers(&yes, "/dev"));
    }

    #[test]
    fn a_way_around_does_not_borrow_trust() {
        let dir = tempfile::TempDir::new().unwrap();
        for d in ["mine", "theirs"] {
            std::fs::create_dir(dir.path().join(d)).unwrap();
        }
        let yes = [name(dir.path().join("mine").to_str().unwrap()).unwrap()];
        let around = dir.path().join("mine").join("..").join("theirs");
        assert!(!covers(&yes, &name(around.to_str().unwrap()).unwrap()));
    }
}
