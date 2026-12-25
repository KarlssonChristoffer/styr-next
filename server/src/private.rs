//! Keeps the history to the user who runs the server. It says at least as much as the key does.
//!
//! On Windows nothing is done here. A new folder gets the access of the one it is in: under the user's own folder that is the
//! user, the system and administrators. A `STYR_HOME` somewhere else can be open to every user of the computer.
use anyhow::Result;
use std::path::Path;

/// What Styr keeps in its folder and says something about the user. SQLite gives its extra files the access of the database.
#[cfg(unix)]
const FILES: [&str; 6] = ["styr.db", "styr.db-wal", "styr.db-shm", "styr.db-journal", "token", "error.txt"];

/// Makes the data folder if it is missing, for this user only. `chosen` is a folder the user has set. When it is there already,
/// who gets into it is the user's decision, and something else may be in it. Styr's own files are closed in both cases.
#[cfg(unix)]
pub fn folder(dir: &Path, chosen: bool) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    // A link leads to a folder that somebody has chosen too.
    let own = !chosen && std::fs::symlink_metadata(dir).is_ok_and(|about| about.is_dir());
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    if own {
        close(dir, 0o700);
    }
    for file in FILES {
        close(&dir.join(file), 0o600);
    }
    Ok(())
}
#[cfg(not(unix))]
pub fn folder(dir: &Path, _: bool) -> Result<()> {
    Ok(std::fs::create_dir_all(dir)?)
}

/// Makes a file for this user only, if there is none. SQLite would let everyone read a new database.
pub fn file(path: &Path) -> Result<()> {
    let mut new = std::fs::OpenOptions::new();
    new.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut new, 0o600);
    new.open(path)?;
    Ok(())
}

/// Takes away what others may do, and gives nobody more. Some file systems have no such thing, and that must not stop Styr.
#[cfg(unix)]
fn close(path: &Path, most: u32) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(about) = std::fs::metadata(path) else { return };
    let mode = about.permissions().mode() & 0o7777;
    if mode & !most & 0o777 != 0
        && let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & most))
    {
        eprintln!("styrd: other users of this computer may be able to read {}: {e}", path.display());
    }
}
