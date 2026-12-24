//! Tells whether a project is still the one it was, when another may have been put at its path. A clone has the same commits and
//! a path can be written in many ways, so this asks the file system for what stays with the `.git` folder itself: through a
//! rename, a restart, a link and another way to write the path, but not in a copy of it. Only looks.
use std::path::Path;

/// None when the file system cannot tell.
pub fn of(project: &str) -> Option<String> {
    let (number, born) = file(&Path::new(project).join(".git")).ok()?;
    Some(format!("{number}-{born}"))
}

/// The number of a deleted folder can go to a new one, so the time it was made counts too. The number of the disk does not: it
/// can change with every restart.
#[cfg(unix)]
fn file(path: &Path) -> std::io::Result<(String, u128)> {
    use std::os::unix::fs::MetadataExt;
    let about = std::fs::metadata(path)?;
    let born = about.created()?.duration_since(std::time::UNIX_EPOCH).map_err(std::io::Error::other)?;
    Ok((format!("{:x}", about.ino()), born.as_nanos()))
}

/// Windows keeps the number of a disk, and what `std` knows of all this is not stable yet.
#[cfg(windows)]
fn file(path: &Path) -> std::io::Result<(String, u128)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    // No access is asked for, only what the folder is, and a folder opens only with this flag.
    let folder = std::fs::OpenOptions::new().access_mode(0).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path)?;
    let mut about = FileInformation::default();
    // SAFETY: the handle is open for the whole call, which fills in one BY_HANDLE_FILE_INFORMATION.
    if unsafe { GetFileInformationByHandle(folder.as_raw_handle(), &mut about) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let number = format!("{:x}-{:x}-{:x}", about.volume, about.index_high, about.index_low);
    Ok((number, u128::from(about.created[1]) << 32 | u128::from(about.created[0])))
}

/// BY_HANDLE_FILE_INFORMATION. Each time is its low half and then its high half.
#[cfg(windows)]
#[repr(C)]
#[derive(Default)]
struct FileInformation {
    attributes: u32,
    created: [u32; 2],
    accessed: [u32; 2],
    written: [u32; 2],
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandle(file: std::os::windows::io::RawHandle, about: *mut FileInformation) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &Path) -> Option<String> {
        of(path.to_str().expect("a path"))
    }

    #[test]
    fn stays_with_the_project_and_not_with_its_path() {
        let dir = tempfile::tempdir().expect("a folder");
        let (project, moved) = (dir.path().join("Project"), dir.path().join("moved"));
        std::fs::create_dir_all(project.join(".git")).expect("a project");
        let first = at(&project);
        assert!(first.is_some());
        std::fs::write(project.join(".git/HEAD"), "changed").expect("a file");
        assert_eq!(at(&project), first, "work in it changes nothing");
        assert_eq!(at(&project.join("..").join("Project")), first, "another way to write it");
        #[cfg(windows)]
        for same in [dir.path().join("PROJECT"), project.canonicalize().expect("the long form")] {
            assert_eq!(at(&same), first, "{}", same.display());
        }

        std::fs::rename(&project, &moved).expect("a move");
        assert_eq!(at(&project), None, "nothing is there");
        std::fs::create_dir_all(project.join(".git")).expect("another project");
        assert_eq!(at(&moved), first);
        assert_ne!(at(&project), first);
    }

    /// Its number may well be used again at once.
    #[test]
    fn a_new_project_does_not_pass_for_a_deleted_one() {
        let dir = tempfile::tempdir().expect("a folder");
        let mut seen = std::collections::HashSet::new();
        for _ in 0..20 {
            std::fs::create_dir(dir.path().join(".git")).expect("a project");
            assert!(seen.insert(at(dir.path()).expect("an identity")));
            std::fs::remove_dir(dir.path().join(".git")).expect("gone");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
