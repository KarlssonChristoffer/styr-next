//! Remembers the files in a separate copy and puts them back. Git lists the files and keeps their exact bytes, in a folder of
//! our own beside its record of the copy. Nothing that is the user's in Git changes: no branch, index, stash, ref or reflog.
//! Nothing here deletes or overwrites a file in the copy. It is moved aside, after what is in it has been stored.
use crate::copy;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File, Metadata};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A file larger than this is left alone and said to be.
const LARGE: u64 = 100 * 1024 * 1024;
/// For one run of Git. A pipe that poses as a list of ignored files, or a disk that is gone, would hold it for ever.
const PATIENCE: Duration = Duration::from_secs(300);
/// At `MANY` points all but the newest `KEPT` go.
const MANY: usize = 40;
const KEPT: usize = 30;
const CHANGED: &str = "Nothing was put back. The files have changed since you looked. Look again.";

/// A path in the copy as Git writes it: with `/`, and any bytes.
type Name = Vec<u8>;

/// What was at a path.
#[derive(Clone, Debug, PartialEq, Hash)]
enum Entry {
    /// Git's name for the content, and the permissions.
    File(String, u32),
    /// Where a link leads. It is never followed.
    Link(Vec<u8>),
    /// Not saved and never touched: why, and how it looked, when that tells whether it has changed.
    Left(String, Option<Stamp>),
}

/// How a file looks from the outside. A program that writes to it changes this.
#[derive(Clone, Debug, PartialEq, Hash, Default)]
struct Stamp {
    size: u64,
    modified: u128,
    /// Any change at all, also a restored `modified`. Windows does not tell.
    changed: u128,
    node: u64,
    mode: u32,
}

impl Stamp {
    fn of(about: &Metadata) -> Self {
        let time = |t: std::io::Result<SystemTime>| t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |t| t.as_nanos());
        #[cfg(unix)]
        let (changed, node) = {
            use std::os::unix::fs::MetadataExt;
            (about.ctime() as u128 * 1_000_000_000 + about.ctime_nsec() as u128, about.ino())
        };
        #[cfg(not(unix))]
        let (changed, node) = (time(about.created()), 0);
        Self { size: about.len(), modified: time(about.modified()), changed, node, mode: mode(about) }
    }

    /// The same file with the same content, after it has been moved. A move counts as a change to some systems.
    fn moved(&self, to: &Self) -> bool {
        Self { changed: 0, ..self.clone() } == Self { changed: 0, ..to.clone() }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut n = text.split(' ');
        let mut next = || n.next();
        Some(Self {
            size: next()?.parse().ok()?,
            modified: next()?.parse().ok()?,
            changed: next()?.parse().ok()?,
            node: next()?.parse().ok()?,
            mode: next()?.parse().ok()?,
        })
    }
}

impl std::fmt::Display for Stamp {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {} {} {} {}", self.size, self.modified, self.changed, self.node, self.mode)
    }
}

fn mode(about: &Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&about.permissions()) & 0o7777;
    #[cfg(not(unix))]
    if about.permissions().readonly() { 0o444 } else { 0o644 }
}

fn set_mode(file: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    return fs::set_permissions(file, std::os::unix::fs::PermissionsExt::from_mode(mode));
    #[cfg(not(unix))]
    {
        let mut permissions = fs::metadata(file)?.permissions();
        permissions.set_readonly(mode & 0o200 == 0);
        fs::set_permissions(file, permissions)
    }
}

/// All files at one time.
#[derive(Clone, Debug, Default)]
struct Files {
    at: BTreeMap<Name, Entry>,
    /// What Git ignored. A folder ends with `/` and counts for all that is in it.
    ignored: Vec<Name>,
    /// Looked for and not there, also if Git would have ignored it.
    absent: BTreeSet<Name>,
    head: String,
}

impl Files {
    /// Whether it may have been there without being saved.
    fn ignores(&self, name: &[u8]) -> bool {
        !self.absent.contains(name)
            && (self.ignored.iter().any(|i| i == name || i.ends_with(b"/") && name.starts_with(i))
                || parents(name).any(|folder| matches!(self.at.get(folder), Some(Entry::Left(..)))))
    }

    /// Every path this knows something about.
    fn known(&self) -> Vec<&Name> {
        self.at.keys().chain(&self.absent).collect()
    }

    fn write(&self, out: &mut impl Write) -> std::io::Result<()> {
        for (name, entry) in &self.at {
            match entry {
                Entry::File(id, mode) => write!(out, "f {mode} {id}\t")?,
                Entry::Link(_) => out.write_all(b"l\t")?,
                Entry::Left(_, stamp) => write!(out, "x {}\t", stamp.as_ref().map(ToString::to_string).unwrap_or_default())?,
            }
            out.write_all(name)?;
            out.write_all(b"\0")?;
            let more = match entry {
                Entry::File(..) => continue,
                Entry::Link(to) => to.as_slice(),
                Entry::Left(why, _) => why.as_bytes(),
            };
            out.write_all(more)?;
            out.write_all(b"\0")?;
        }
        for (kind, name) in self.ignored.iter().map(|n| (b"i\t", n)).chain(self.absent.iter().map(|n| (b"n\t", n))) {
            out.write_all(kind)?;
            out.write_all(name)?;
            out.write_all(b"\0")?;
        }
        // Tells a whole list from one that was cut off.
        out.write_all(b"end\t\0")
    }

    fn read(bytes: &[u8], head: String) -> Result<Self> {
        const DAMAGED: &str = "This undo point is damaged. Nothing was changed.";
        let mut files = Self { head, ..Self::default() };
        let mut parts = bytes.split(|b| *b == 0);
        loop {
            let part = parts.next().context(DAMAGED)?;
            let tab = part.iter().position(|b| *b == b'\t').context(DAMAGED)?;
            let (about, name) = (std::str::from_utf8(&part[..tab])?, part[tab + 1..].to_vec());
            let (kind, about) = about.split_once(' ').unwrap_or((about, ""));
            let entry = match kind {
                "end" => return Ok(files),
                "i" => {
                    files.ignored.push(name);
                    continue;
                }
                "n" => {
                    files.absent.insert(name);
                    continue;
                }
                "f" => {
                    let (mode, id) = about.split_once(' ').context(DAMAGED)?;
                    ensure!(id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit()), DAMAGED);
                    Entry::File(id.into(), mode.parse()?)
                }
                "l" => Entry::Link(parts.next().context(DAMAGED)?.to_vec()),
                "x" => Entry::Left(String::from_utf8_lossy(parts.next().context(DAMAGED)?).into(), Stamp::parse(about)),
                _ => bail!(DAMAGED),
            };
            // The list is a file like any other. A path in it may never lead out of the copy or into Git's own folder.
            ensure!(inside(&name), DAMAGED);
            files.at.insert(name, entry);
        }
    }
}

fn inside(name: &[u8]) -> bool {
    name.split(|b| *b == b'/').all(|part| {
        let strange = cfg!(windows) && part.iter().any(|b| matches!(b, b'\\' | b':'));
        !part.is_empty() && part != b"." && part != b".." && !part.eq_ignore_ascii_case(b".git") && !strange
    })
}

/// The folders a path is in, the outermost first. In that order nothing is ever looked at through a link.
fn parents(name: &[u8]) -> impl Iterator<Item = &[u8]> {
    name.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| &name[..at])
}

fn shown(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into()
}

/// About a point, on the first line of its file.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct Point {
    #[serde(skip_deserializing)]
    pub id: String,
    /// The message the agent then started on.
    pub uuid: Option<String>,
    pub at: i64,
    /// Why there is nothing to go back to.
    pub missing: Option<String>,
    /// The state just before files were put back, so that can be undone.
    pub back: bool,
    /// The point they were put back to.
    pub to: Option<String>,
    /// Putting back was finished. False when it was cut off halfway.
    #[serde(default, skip_deserializing)]
    pub done: bool,
    /// The note about it in the thread.
    #[serde(default, skip_deserializing)]
    pub note: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
}

/// What putting back would do, for the user to read first.
#[derive(Serialize, Debug, Default)]
pub struct Look {
    pub files: Vec<Change>,
    /// Left as they are, and why.
    pub kept: Vec<Kept>,
    pub commits: usize,
    /// The branch points at something else, but has no new commits.
    pub moved: bool,
    /// Shown again with the yes, so that it counts for exactly this.
    pub seen: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Change {
    /// change, restore or remove
    pub what: &'static str,
    pub path: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Kept {
    pub path: String,
    pub why: String,
}

/// All files, as they are now, and how each looked while it was read.
struct Scan {
    files: Files,
    stamps: BTreeMap<Name, Stamp>,
}

#[derive(Default)]
struct Plan {
    remove: BTreeSet<Name>,
    write: BTreeSet<Name>,
    kept: Vec<Kept>,
}

/// Where new content is stored and what is not stored twice.
#[derive(Clone, Copy, PartialEq)]
enum Keep {
    /// Unless the project has it.
    New,
    /// All of it, in an empty folder. For `store_anew`.
    All,
    /// Nothing. Only tells the name of the content.
    Nothing,
}

/// A thread's separate copy.
#[derive(Clone)]
pub struct Copy {
    root: PathBuf,
    /// The same, as other programs want it written.
    cwd: PathBuf,
    record: PathBuf,
    objects: PathBuf,
    store: PathBuf,
}

/// A snapshot that is on disk but does not count until `Copy::commit`.
pub struct Taken(PathBuf);

impl Drop for Taken {
    fn drop(&mut self) {
        fs::remove_file(&self.0).ok();
    }
}

/// One at a time in each copy.
fn alone(store: &Path) -> Arc<Mutex<()>> {
    static ALL: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);
    ALL.lock().unwrap_or_else(|e| e.into_inner()).entry(store.into()).or_default().clone()
}

macro_rules! alone {
    ($copy:expr) => {
        let lock = alone(&$copy.store);
        let _alone = lock.lock().unwrap_or_else(|e| e.into_inner());
    };
}

fn no_file(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory)
}

fn look_at(path: &Path) -> Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(about) => Ok(Some(about)),
        Err(e) if no_file(&e) => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Styr cannot look at {}", path.display())),
    }
}

/// On disk also after a power cut, as far as the system tells.
fn write_whole(path: &Path, write: impl FnOnce(&mut std::io::BufWriter<File>) -> Result<()>) -> Result<()> {
    let mut out = std::io::BufWriter::new(File::create(path)?);
    write(&mut out)?;
    out.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_all()?;
    Ok(())
}

fn sync_folder(path: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = File::open(path) {
        folder.sync_all().ok();
    }
    #[cfg(not(unix))]
    let _ = path;
}

impl Copy {
    /// The copy the engine made for this thread, when `folder` is that. Never another copy, or one that is not Git's any more.
    pub fn of(thread: &str, folder: &Path) -> Option<Self> {
        let name = copy::name(thread);
        let same = |a: &std::ffi::OsStr| if cfg!(windows) { a.eq_ignore_ascii_case(&name) } else { a == name.as_str() };
        if !folder.file_name().is_some_and(same) || !folder.parent().is_some_and(copy::copy_root) {
            return None;
        }
        if !fs::symlink_metadata(folder).ok()?.is_dir() {
            return None;
        }
        let project = folder.ancestors().nth(3)?.join(".git").canonicalize().ok()?;
        let record = project.join("worktrees").join(&name);
        if !copy::points_to(folder, &record).unwrap_or(false) {
            return None;
        }
        let root = folder.canonicalize().ok()?;
        Some(Self { root, cwd: folder.into(), objects: project.join("objects"), store: record.join("styr-undo"), record })
    }

    /// Git has put every file in place.
    pub fn whole(&self) -> bool {
        let there = |name: &str| self.record.join(name).exists();
        there("index") && !there("index.lock") && !fs::read(self.record.join("locked")).is_ok_and(|why| why.starts_with(b"initializing"))
    }

    fn at(&self, name: &[u8]) -> PathBuf {
        // The long form of a Windows path takes no `/`, and is what allows long ones.
        name.split(|b| *b == b'/').fold(self.root.clone(), |path, part| path.join(os(part)))
    }

    /// Reads the project's settings, but starts nothing they name and uses no network.
    fn git(&self, folder: &Path) -> Command {
        let mut git = Command::new("git");
        for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().to_uppercase().starts_with("GIT_")) {
            git.env_remove(name);
        }
        git.envs([("GIT_OPTIONAL_LOCKS", "0"), ("GIT_NO_LAZY_FETCH", "1"), ("GIT_ALLOW_PROTOCOL", "none"), ("LC_ALL", "C")]);
        git.args(["-c", "core.fsmonitor=false", "-c", "core.longpaths=true"]);
        let mut own = std::ffi::OsString::from("--git-dir=");
        own.push(plain(&self.record));
        let mut tree = std::ffi::OsString::from("--work-tree=");
        tree.push(plain(&self.cwd));
        git.args([own, tree]).current_dir(plain(folder)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        crate::claude::quiet(&mut git);
        git
    }

    fn objects(&self, folder: &Path, keep: Keep) -> Command {
        let mut git = self.git(folder);
        git.env("GIT_OBJECT_DIRECTORY", plain(&self.store.join(if keep == Keep::All { "fresh" } else { "objects" })));
        if keep == Keep::All {
            // One file for each, whatever the user has set. Nothing larger is stored.
            git.args(["-c", "core.bigFileThreshold=1g"]);
        } else {
            git.env("GIT_ALTERNATE_OBJECT_DIRECTORIES", listed(&plain(&self.objects)));
        }
        git
    }

    /// Stores what is in some files, as it is and without following anything that changes it on the way. None for one that
    /// cannot be read. Names are in `folder`.
    fn hash(&self, folder: &Path, names: &[&Name], keep: Keep) -> Result<Vec<Option<String>>> {
        let part = names.len().div_ceil(4).max(200);
        let parts = std::thread::scope(|all| {
            let parts: Vec<_> = names.chunks(part).map(|names| all.spawn(move || self.hash_part(folder, names, keep))).collect();
            parts.into_iter().map(|p| p.join().unwrap_or_else(|_| bail!("Styr could not read the files."))).collect::<Result<Vec<_>>>()
        })?;
        Ok(parts.into_iter().flatten().collect())
    }

    fn hash_part(&self, folder: &Path, names: &[&Name], keep: Keep) -> Result<Vec<Option<String>>> {
        let mut ids: Vec<Option<String>> = vec![];
        while ids.len() < names.len() {
            let left = &names[ids.len()..];
            // One name on each line, except those that would be two.
            let strange = |name: &&Name| name.iter().any(|b| matches!(b, b'\n' | b'\r'));
            let some = match left.iter().position(strange) {
                Some(0) => &left[..1],
                Some(at) => &left[..at],
                None => left,
            };
            let mut git = self.objects(folder, keep);
            git.args(["hash-object", "--no-filters"]);
            if keep != Keep::Nothing {
                git.arg("-w");
            }
            let mut input = vec![];
            if strange(&some[0]) {
                git.arg("--").arg(os(&[b"./", some[0].as_slice()].concat()));
            } else {
                git.arg("--stdin-paths");
                for name in some {
                    input.extend_from_slice(b"./");
                    input.extend_from_slice(name);
                    input.push(b'\n');
                }
            }
            let (said, error) = answer(git, input)?;
            let before = ids.len();
            ids.extend(String::from_utf8_lossy(&said).lines().map(|id| Some(id.trim().to_string())));
            let Some(error) = error else {
                ensure!(ids.len() == before + some.len(), "Git left out a file.");
                continue;
            };
            // It stops at the first file it cannot read. Go on with the next, unless something else is wrong.
            let stopped = names.get(ids.len()).context(error.clone())?;
            let path = stopped.split(|b| *b == b'/').fold(folder.to_path_buf(), |path, part| path.join(os(part)));
            match File::open(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => ids.push(None),
                _ => bail!("{error}"),
            }
        }
        Ok(ids)
    }

    /// Reads every file, and with `cached` only those that look different from last time. `also` are paths to look at even if
    /// Git ignores them now.
    fn scan(&self, also: &[&Name], cached: bool) -> Result<Scan> {
        fs::create_dir_all(self.store.join("objects"))?;
        let began = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let list = |args: &'static [&'static str]| {
            let mut git = self.git(&self.root);
            git.args(args);
            move || -> Result<Vec<Name>> {
                let (said, error) = answer(git, vec![])?;
                if let Some(error) = error {
                    bail!("{error}");
                }
                Ok(said.split(|b| *b == 0).filter(|name| !name.is_empty()).map(<[u8]>::to_vec).collect())
            }
        };
        let (tracked, others, ignored, committed, head) = std::thread::scope(|all| {
            let tracked = all.spawn(list(&["ls-files", "-z", "-s"]));
            let others = all.spawn(list(&["ls-files", "-z", "-o", "--exclude-standard"]));
            let ignored = all.spawn(list(&["ls-files", "-z", "-o", "-i", "--exclude-standard", "--directory"]));
            // Without a commit there is nothing in it, and Git says that it failed.
            let committed = all.spawn(list(&["ls-tree", "-r", "-z", "HEAD"]));
            let head = self.head();
            let end = |t: std::thread::ScopedJoinHandle<'_, Result<Vec<Name>>>| t.join().unwrap_or_else(|_| bail!("Git gave no answer."));
            Ok::<_, anyhow::Error>((end(tracked)?, end(others)?, end(ignored)?, end(committed).unwrap_or_default(), head?))
        })?;
        let mut files = Files { head, ..Files::default() };
        let mut names = BTreeSet::new();
        for line in tracked {
            let tab = line.iter().position(|b| *b == b'\t').context("Git gave a strange answer.")?;
            let name = line[tab + 1..].to_vec();
            if line.starts_with(b"160000") {
                files.at.insert(name, Entry::Left("A Git project of its own".into(), None));
            } else {
                names.insert(name);
            }
        }
        for name in others.into_iter().chain(also.iter().map(|name| name.to_vec())) {
            match name.strip_suffix(b"/") {
                Some(project) => drop(files.at.insert(project.to_vec(), Entry::Left("A Git project of its own".into(), None))),
                None => drop(names.insert(name)),
            }
        }
        // A folder is also listed when only some kinds of files are ignored in it. Then those follow, one by one.
        let in_next = |at: usize| ignored.get(at + 1).is_some_and(|next| ignored[at].ends_with(b"/") && next.starts_with(&ignored[at]));
        files.ignored = (0..ignored.len()).filter(|at| !in_next(*at)).map(|at| ignored[at].clone()).collect();

        let names = if cfg!(any(windows, target_os = "macos")) { self.as_written(names) } else { names };

        let known = if cached { self.known() } else { HashMap::new() };
        let mut stamps = BTreeMap::new();
        let mut folders = HashMap::new();
        let mut read = vec![];
        let mut instead = vec![];
        for name in names {
            // Through a link in the way, this would be a file somewhere else.
            if !inside(&name) || files.at.contains_key(&name) || !self.in_real_folders(&name, &mut folders)? {
                continue;
            }
            let path = self.at(&name);
            let Some(about) = look_at(&path)? else { continue };
            let stamp = Stamp::of(&about);
            if about.is_symlink() {
                let entry = if cfg!(unix) { Entry::Link(bytes(fs::read_link(&path)?)) } else { Entry::Left("A link".into(), None) };
                stamps.insert(name.clone(), stamp);
                files.at.insert(name, entry);
            } else if about.is_dir() {
                // What is in it is listed by itself.
                instead.push(name);
            } else if !about.is_file() {
                files.at.insert(name, Entry::Left("Not an ordinary file".into(), None));
            } else if about.len() > LARGE {
                files.at.insert(name, Entry::Left("Over 100 MB".into(), Some(stamp)));
            } else {
                match known.get(&name) {
                    Some((before, id)) if *before == stamp => drop(files.at.insert(name.clone(), Entry::File(id.clone(), stamp.mode))),
                    _ => read.push(name.clone()),
                }
                stamps.insert(name, stamp);
            }
        }
        // Read again what changed while it was read.
        for round in 0.. {
            ensure!(round < 3, "The files keep changing.");
            let ids = self.hash(&self.root, &read.iter().collect::<Vec<_>>(), Keep::New)?;
            let mut again = vec![];
            for (name, id) in std::mem::take(&mut read).into_iter().zip(ids) {
                let now = look_at(&self.at(&name))?.as_ref().map(Stamp::of).context("The files keep changing.")?;
                if stamps.get(&name) != Some(&now) {
                    stamps.insert(name.clone(), now);
                    again.push(name);
                    continue;
                }
                let entry = id.map_or_else(|| Entry::Left("Styr cannot read it".into(), None), |id| Entry::File(id, now.mode));
                files.at.insert(name, entry);
            }
            if again.is_empty() {
                break;
            }
            read = again;
        }
        self.keep_loose(&files, &committed)?;
        self.once(&mut files, &mut stamps);
        // Git does not tell that it ignores a folder where it knows of a file.
        for folder in instead {
            self.unlisted(&folder, &mut files)?;
        }
        files.absent = also.iter().filter(|name| !files.at.contains_key(**name)).map(|name| name.to_vec()).collect();
        if cached {
            // Only makes the next one faster.
            self.remember(&files, &stamps, began).ok();
        }
        Ok(Scan { files, stamps })
    }

    /// The project can have content that nothing there refers to any more, such as what was only staged. Git throws that away
    /// one day, so only what is in the commit is left to the project.
    fn keep_loose(&self, files: &Files, committed: &[Name]) -> Result<()> {
        let id =
            |line: &Name| Some(String::from_utf8_lossy(line.split(|b| *b == b'\t').next()?.rsplit(|b| *b == b' ').next()?).into_owned());
        let committed: HashSet<String> = committed.iter().filter_map(id).collect();
        let loose = files.at.iter().filter_map(|(name, entry)| match entry {
            Entry::File(id, _) if !committed.contains(id) && !fs::metadata(self.object(id)).is_ok_and(|about| about.len() > 0) => {
                Some((name, id))
            }
            _ => None,
        });
        let (names, ids): (Vec<&Name>, Vec<&String>) = loose.unzip();
        if !names.is_empty() {
            let stored = self.store_anew(&names, false)?;
            ensure!(stored.iter().map(Option::as_ref).eq(ids.into_iter().map(Some)), "The files keep changing.");
        }
        Ok(())
    }

    /// Where Git puts content in our own store.
    fn object(&self, id: &str) -> PathBuf {
        self.store.join("objects").join(&id[..2]).join(&id[2..])
    }

    /// Names as they are on the disk, where Name and name are the same file and Git may know it by the other one.
    fn as_written(&self, names: BTreeSet<Name>) -> BTreeSet<Name> {
        let mut folders: HashMap<Name, HashMap<String, Vec<Name>>> = HashMap::new();
        let mut written = |name: Name| {
            let mut real: Name = vec![];
            for part in name.split(|b| *b == b'/') {
                let there = folders.entry(real.clone()).or_insert_with_key(|folder| {
                    let mut there: HashMap<String, Vec<Name>> = HashMap::new();
                    let folder = if folder.is_empty() { self.root.clone() } else { self.at(folder) };
                    // Never what is behind a link.
                    let whole = fs::symlink_metadata(&folder).is_ok_and(|about| about.is_dir());
                    for entry in whole.then(|| fs::read_dir(folder)).into_iter().flatten().flatten().flatten() {
                        let name = bytes(entry.file_name().into());
                        there.entry(shown(&name).to_lowercase()).or_default().push(name);
                    }
                    there
                });
                let part = match there.get(&shown(part).to_lowercase()).map(Vec::as_slice) {
                    Some([one]) => one,
                    _ => part,
                };
                if !real.is_empty() {
                    real.push(b'/');
                }
                real.extend_from_slice(part);
            }
            real
        };
        names.into_iter().map(&mut written).collect()
    }

    /// Counts everything in a folder that was not listed as ignored.
    fn unlisted(&self, folder: &[u8], files: &mut Files) -> Result<()> {
        for entry in fs::read_dir(self.at(folder))? {
            let entry = entry?;
            let name = [folder, b"/", &bytes(entry.file_name().into())].concat();
            if files.at.contains_key(&name) || files.ignores(&name) {
                continue;
            }
            match entry.file_type()?.is_dir() {
                true => self.unlisted(&name, files)?,
                false => files.ignored.push(name),
            }
        }
        Ok(())
    }

    /// Where Name and name are the same file, only the way it is written on the disk counts. Otherwise a new name for it would
    /// look like one file to remove and another to leave.
    fn once(&self, files: &mut Files, stamps: &mut BTreeMap<Name, Stamp>) {
        let mut alike: HashMap<String, Vec<&Name>> = HashMap::new();
        for name in stamps.keys() {
            alike.entry(shown(name).to_lowercase()).or_default().push(name);
        }
        let mut twice = vec![];
        for names in alike.into_values().filter(|names| names.len() > 1) {
            let real: Vec<_> = names.iter().map(|name| self.at(name).canonicalize().ok()).collect();
            for (n, name) in names.iter().enumerate() {
                let other = real.iter().enumerate().any(|(m, path)| m != n && path.is_some() && *path == real[n]);
                if other && real[n].as_ref() != Some(&self.at(name)) {
                    twice.push(name.to_vec());
                }
            }
        }
        for name in twice {
            // A link has the real name of what it leads to, which says nothing about its own.
            if !matches!(files.at.get(&name), Some(Entry::Link(_))) {
                files.at.remove(&name);
                stamps.remove(&name);
            }
        }
    }

    fn head(&self) -> Result<String> {
        let mut git = self.git(&self.root);
        git.args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]);
        Ok(String::from_utf8_lossy(&answer(git, vec![])?.0).trim().into())
    }

    /// Whether every folder on the way is a real one.
    fn in_real_folders(&self, name: &[u8], seen: &mut HashMap<Name, bool>) -> Result<bool> {
        for folder in parents(name) {
            let real = match seen.get(folder) {
                Some(real) => *real,
                None => {
                    let real = look_at(&self.at(folder))?.is_some_and(|about| about.is_dir());
                    seen.insert(folder.to_vec(), real);
                    real
                }
            };
            if !real {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// What was in the files last time, by how they looked.
    fn known(&self) -> HashMap<Name, (Stamp, String)> {
        let bytes = fs::read(self.store.join("seen")).unwrap_or_default();
        let one = |part: &[u8]| {
            let tab = part.iter().position(|b| *b == b'\t')?;
            let (id, stamp) = std::str::from_utf8(&part[..tab]).ok()?.split_once(' ')?;
            Some((part[tab + 1..].to_vec(), (Stamp::parse(stamp)?, id.to_string())))
        };
        bytes.split(|b| *b == 0).filter_map(one).collect()
    }

    fn remember(&self, files: &Files, stamps: &BTreeMap<Name, Stamp>, began: u128) -> Result<()> {
        let new = self.store.join("seen.new");
        let mut out = std::io::BufWriter::new(File::create(&new)?);
        for (name, entry) in &files.at {
            let (Entry::File(id, _), Some(stamp)) = (entry, stamps.get(name)) else { continue };
            // Written so close to being read that one more write could leave the same time. Some systems count whole seconds.
            let last = stamp.modified.max(stamp.changed);
            let close = if last % 1_000_000_000 == 0 { 2_000_000_000 } else { 100_000_000 };
            if last + close < began {
                write!(out, "{id} {stamp}\t")?;
                out.write_all(name)?;
                out.write_all(b"\0")?;
            }
        }
        out.flush()?;
        fs::rename(new, self.store.join("seen"))?;
        Ok(())
    }

    /// Remembers all files as they are now.
    pub fn take(&self, about: &Point) -> Result<Taken> {
        alone!(self);
        let scan = self.scan(&[], true)?;
        self.save(about, &scan.files)
    }

    /// Only why there is no snapshot.
    pub fn missing(&self, about: &Point) -> Result<Taken> {
        self.save(about, &Files::default())
    }

    fn save(&self, about: &Point, files: &Files) -> Result<Taken> {
        let points = self.store.join("points");
        fs::create_dir_all(&points)?;
        let new = Taken(points.join(format!("new-{}", uuid::Uuid::new_v4())));
        write_whole(&new.0, |out| {
            serde_json::to_writer(&mut *out, &Point { head: files.head.clone(), ..about.clone() })?;
            out.write_all(b"\n")?;
            Ok(files.write(out)?)
        })?;
        Ok(new)
    }

    /// Makes a snapshot count. Gives its ID.
    pub fn commit(&self, taken: Taken) -> Result<String> {
        let points = self.store.join("points");
        let last = self.numbers()?.last().copied().unwrap_or(0);
        let id = format!("{:08}", last + 1);
        fs::rename(&taken.0, points.join(&id))?;
        sync_folder(&points);
        Ok(id)
    }

    fn numbers(&self) -> Result<Vec<u32>> {
        let mut found = vec![];
        let points = match fs::read_dir(self.store.join("points")) {
            Ok(points) => points,
            Err(e) if no_file(&e) => return Ok(found),
            Err(e) => return Err(e.into()),
        };
        for entry in points {
            found.extend(entry?.file_name().to_str().and_then(|name| name.parse::<u32>().ok()));
        }
        found.sort_unstable();
        Ok(found)
    }

    /// Every point, the oldest first. One that cannot be read is left out.
    pub fn points(&self) -> Result<Vec<Point>> {
        Ok(self.numbers()?.into_iter().filter_map(|n| self.point(&format!("{n:08}")).ok()).collect())
    }

    fn point(&self, id: &str) -> Result<Point> {
        let mut line = String::new();
        BufReader::new(File::open(self.store.join("points").join(id))?).read_line(&mut line)?;
        let mut point: Point = serde_json::from_str(&line)?;
        let done = fs::read_to_string(self.store.join("points").join(format!("done-{id}"))).ok();
        point.note = done.as_ref().and_then(|note| note.trim().parse().ok());
        point.done = done.is_some();
        point.id = id.into();
        Ok(point)
    }

    fn files(&self, id: &str) -> Result<Files> {
        const GONE: &str = "This undo point is no longer there. Styr keeps the newest ones.";
        ensure!(id.len() == 8 && id.bytes().all(|b| b.is_ascii_digit()), GONE);
        let point = self.point(id).context(GONE)?;
        if let Some(why) = point.missing {
            bail!("There is no undo point here. {why}");
        }
        let bytes = fs::read(self.store.join("points").join(id))?;
        let line = bytes.iter().position(|b| *b == b'\n').context(GONE)?;
        Files::read(&bytes[line + 1..], point.head)
    }

    /// What would change on the way back to a point. Changes nothing in the copy.
    pub fn look(&self, id: &str) -> Result<Look> {
        alone!(self);
        let target = self.files(id)?;
        let now = self.scan(&target.known(), false)?;
        let plan = self.plan(&target, &now)?;
        let what = |name: &Name| Change {
            what: if plan.remove.contains(name) {
                "remove"
            } else if now.files.at.contains_key(name) {
                "change"
            } else {
                "restore"
            },
            path: shown(name),
        };
        let files: Vec<_> = plan.remove.union(&plan.write).map(what).collect();
        if files.is_empty() {
            // One that was cut off so early or so late that nothing is left to do is settled.
            self.settle(|point| point.id == id || point.to.as_deref() == Some(id))?;
        }
        let mut commits = 0;
        let moved = now.files.head != target.head;
        if moved && !target.head.is_empty() && !now.files.head.is_empty() {
            let mut git = self.git(&self.root);
            git.args(["rev-list", "--count", &format!("{}..{}", target.head, now.files.head)]);
            commits = String::from_utf8_lossy(&answer(git, vec![])?.0).trim().parse().unwrap_or(0);
        }
        Ok(Look { files, kept: plan.kept, commits, moved: moved && commits == 0, seen: seen(id, &now) })
    }

    fn plan(&self, target: &Files, now: &Scan) -> Result<Plan> {
        let mut plan = Plan::default();
        let names: BTreeSet<&Name> = target.at.keys().chain(now.files.at.keys()).collect();
        for name in names {
            let mut keep = |why: &str| plan.kept.push(Kept { path: shown(name), why: why.into() });
            match (target.at.get(name), now.files.at.get(name)) {
                (Some(then), Some(now)) if then == now && !matches!(then, Entry::Left(_, None)) => {}
                (Some(Entry::Left(why, _)), None) if look_at(&self.at(name))?.is_none() => {
                    keep(&format!("{why}. It is gone, and Styr did not save it."))
                }
                (_, Some(Entry::Left(why, _))) | (Some(Entry::Left(why, _)), _) => keep(why),
                (Some(_), _) => drop(plan.write.insert(name.clone())),
                (None, Some(_)) if target.ignores(name) => keep("Styr did not save it then"),
                (None, _) => drop(plan.remove.insert(name.clone())),
            }
        }
        // Nothing that was not listed may be in the way.
        for name in &plan.write {
            let mut gone = false;
            for folder in parents(name) {
                if look_at(&self.at(folder))?.is_some_and(|about| !about.is_dir()) {
                    ensure!(plan.remove.contains(folder), "Nothing was put back. {} is in the way of {}.", shown(folder), shown(name));
                    // Nothing is in a file, and what is behind a link is not here.
                    gone = true;
                    break;
                }
            }
            if !gone {
                self.only_listed(name, &plan)?;
            }
        }
        Ok(plan)
    }

    /// Where a file is to come, only what goes away may be, also inside a folder.
    fn only_listed(&self, name: &[u8], plan: &Plan) -> Result<()> {
        if plan.write.contains(name) && self.at(name).symlink_metadata().is_ok_and(|about| !about.is_dir()) || plan.remove.contains(name) {
            return Ok(());
        }
        let folder = match fs::read_dir(self.at(name)) {
            Ok(folder) => folder,
            Err(e) if no_file(&e) => return Ok(()),
            Err(e) => return Err(e).with_context(|| format!("Nothing was put back. {} is in the way.", shown(name))),
        };
        for entry in folder {
            let entry = entry?;
            let inner = [name, b"/", &bytes(entry.file_name().into())].concat();
            if entry.file_type()?.is_dir() {
                self.only_listed(&inner, plan)?;
            } else {
                ensure!(plan.remove.contains(&inner), "Nothing was put back. {} is in the way.", shown(&inner));
            }
        }
        Ok(())
    }

    /// Puts all files back to a point, if they are still as `seen` in a `look`. Either all of it is done or, unless the program
    /// ends halfway, nothing. The state before is a point of its own. Gives its ID, for `finish`, and how many files changed.
    pub fn back(&self, id: &str, saw: &str, at: i64) -> Result<(String, usize)> {
        alone!(self);
        let target = self.files(id)?;
        let now = self.scan(&target.known(), false)?;
        ensure!(seen(id, &now) == saw, CHANGED);
        let plan = self.plan(&target, &now)?;
        let changes = plan.remove.union(&plan.write).count();
        ensure!(changes > 0, "There is nothing to put back. The files are already as they were then.");

        // First of all what is about to go, in our own store whatever the project has.
        let going: Vec<&Name> = plan.remove.union(&plan.write).filter(|n| matches!(now.files.at.get(*n), Some(Entry::File(..)))).collect();
        let ids = self.store_anew(&going, true).context("Nothing was put back. The files could not be saved first.")?;
        let same = going
            .iter()
            .zip(ids)
            .all(|(name, id)| matches!(now.files.at.get(*name), Some(Entry::File(had, _)) if Some(had) == id.as_ref()));
        ensure!(same, CHANGED);
        let about = Point { at, back: true, to: Some(id.into()), ..Point::default() };
        let before = self.commit(self.save(&about, &now.files)?)?;

        let (new, old) = (self.store.join(format!("new-{before}")), self.store.join(format!("old-{before}")));
        let mut moves = Moves::default();
        let done = self.stage(&target, &plan, &new).and_then(|()| self.swap(&plan, &now, &new, &old, &mut moves));
        if let Err(why) = done {
            // Unless all can be moved back, whatever is left there stays.
            let whole = moves.back();
            if let Err(stuck) = whole {
                bail!(
                    "{why:#} Some files were put back and some could not be moved again: {stuck:#}. Nothing is lost. Choose in the thread how to go on."
                );
            }
            fs::remove_dir_all(&new).ok();
            // Empty now: all that was moved here has been moved back.
            fs::remove_dir(&old).ok();
            fs::remove_file(self.store.join("points").join(&before)).ok();
            bail!("Nothing was put back. {why:#}");
        }
        fs::remove_dir_all(&new).ok();
        Ok((before, changes))
    }

    /// Stores what is in some files anew, also when it seems to be stored already: a power cut can leave content that is there
    /// but empty, and Git does not look. With `lasting` it is on the disk when this ends, which Git leaves to the system.
    fn store_anew(&self, names: &[&Name], lasting: bool) -> Result<Vec<Option<String>>> {
        let fresh = self.store.join("fresh");
        fs::remove_dir_all(&fresh).ok();
        fs::create_dir_all(&fresh)?;
        let ids = self.hash(&self.root, names, Keep::All)?;
        let mut folders = BTreeSet::from([self.store.join("objects")]);
        for id in ids.iter().flatten().collect::<BTreeSet<_>>() {
            let (new, object) = (fresh.join(&id[..2]).join(&id[2..]), self.object(id));
            // Git makes them read-only, and Windows then neither forces them to the disk nor replaces them.
            #[cfg(windows)]
            for file in [&new, &object] {
                set_mode(file, 0o644).ok();
            }
            if lasting {
                File::options().read(true).write(cfg!(windows)).open(&new)?.sync_all()?;
            }
            let folder = self.store.join("objects").join(&id[..2]);
            fs::create_dir_all(&folder)?;
            fs::rename(&new, &object)?;
            folders.insert(folder);
        }
        if lasting {
            folders.iter().for_each(|folder| sync_folder(folder));
        }
        fs::remove_dir_all(&fresh).ok();
        Ok(ids)
    }

    /// Writes what is to come, beside the store. The copy is not touched, so a full disk stops here.
    fn stage(&self, target: &Files, plan: &Plan, new: &Path) -> Result<()> {
        fs::create_dir(new)?;
        let mut files = vec![];
        for (n, name) in plan.write.iter().enumerate() {
            match target.at.get(name) {
                Some(Entry::File(id, mode)) => files.push((n.to_string().into_bytes(), id, *mode)),
                #[cfg(unix)]
                Some(Entry::Link(to)) => std::os::unix::fs::symlink(os(to), new.join(n.to_string()))?,
                _ => bail!("Styr cannot put back {}.", shown(name)),
            }
        }
        if files.is_empty() {
            return Ok(());
        }
        let mut git = self.objects(&self.root, Keep::New);
        git.args(["cat-file", "--batch"]).stderr(Stdio::null());
        let asked = files.iter().map(|(_, id, _)| format!("{id}\n")).collect::<String>();
        let mut git = Running::start(git, asked.into_bytes())?;
        let mut said = BufReader::new(git.0.stdout.take().context("no answer from Git")?);
        for (n, id, _) in &files {
            let mut line = String::new();
            said.read_line(&mut line)?;
            let size =
                line.strip_prefix(id.as_str()).and_then(|l| l.trim().strip_prefix("blob ")).and_then(|size| size.parse::<u64>().ok());
            let size = size.context("Git no longer has everything that is needed for this undo point.")?;
            let mut out = File::create(new.join(os(n)))?;
            ensure!(std::io::copy(&mut (&mut said).take(size), &mut out)? == size, "Git broke off.");
            out.sync_all()?;
            ensure!(said.read(&mut [0])? == 1, "Git broke off.");
        }
        drop(git);
        let ids = self.hash(new, &files.iter().map(|(n, ..)| n).collect::<Vec<_>>(), Keep::Nothing)?;
        for ((n, id, mode), found) in files.iter().zip(ids) {
            ensure!(found.as_ref() == Some(id), "What Styr had saved is damaged.");
            set_mode(&new.join(os(n)), *mode)?;
        }
        Ok(())
    }

    /// Moves files out of the way and new ones in.
    fn swap(&self, plan: &Plan, now: &Scan, new: &Path, old: &Path, moves: &mut Moves) -> Result<()> {
        fs::create_dir(old)?;
        for (n, name) in plan.remove.iter().chain(&plan.write).enumerate() {
            let path = self.at(name);
            let found = match self.in_real_folders(name, &mut HashMap::new())? {
                true => look_at(&path)?.filter(|about| !about.is_dir()).as_ref().map(Stamp::of),
                false => None,
            };
            let had = now.stamps.get(name);
            ensure!(found.as_ref() == had, "{} changed meanwhile.", shown(name));
            let Some(had) = had else { continue };
            let aside = old.join(n.to_string());
            moves.go(&path, &aside).with_context(|| format!("{} could not be moved. Another program may have it open.", shown(name)))?;
            // Between the last look and the move it could still have been written to.
            ensure!(look_at(&aside)?.is_some_and(|about| had.moved(&Stamp::of(&about))), "{} changed meanwhile.", shown(name));
        }
        // Folders that this left empty, unless something comes there. The innermost first.
        let coming: HashSet<&[u8]> = plan.write.iter().flat_map(|name| parents(name)).collect();
        let mut empty: Vec<&[u8]> = plan.remove.iter().flat_map(|name| parents(name)).filter(|folder| !coming.contains(folder)).collect();
        empty.sort_unstable_by_key(|folder| std::cmp::Reverse(folder.len()));
        empty.dedup();
        for folder in empty {
            fs::remove_dir(self.at(folder)).ok();
        }
        for (n, name) in plan.write.iter().enumerate() {
            let path = self.at(name);
            if look_at(&path)?.is_some_and(|about| about.is_dir()) {
                remove_empty(&path).with_context(|| format!("{} is in the way.", shown(name)))?;
            }
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder)?;
            }
            ensure!(self.in_real_folders(name, &mut HashMap::new())? && look_at(&path)?.is_none(), "{} changed meanwhile.", shown(name));
            moves.put(&new.join(n.to_string()), &path).with_context(|| format!("{} could not be put back.", shown(name)))?;
        }
        for (_, to, _) in &moves.0 {
            if let Some(folder) = to.parent().filter(|folder| *folder != old) {
                sync_folder(folder);
            }
        }
        Ok(())
    }

    fn settle(&self, which: impl Fn(&Point) -> bool) -> Result<()> {
        for point in self.points()?.iter().filter(|p| p.back && !p.done && which(p)) {
            fs::write(self.store.join("points").join(format!("done-{}", point.id)), "")?;
        }
        Ok(())
    }

    /// Marks a way back as finished, with the note that tells about it. Any that was cut off before is settled with it.
    pub fn finish(&self, id: &str, note: i64) -> Result<()> {
        alone!(self);
        self.settle(|point| point.id != id)?;
        write_whole(&self.store.join("points").join(format!("done-{id}")), |out| Ok(write!(out, "{note}")?))?;
        // Stored in full and checked. What was cut off earlier is left where it is.
        fs::remove_dir_all(self.store.join(format!("old-{id}"))).ok();
        Ok(())
    }

    /// Keeps the newest points, any that was cut off, and what they need.
    pub fn tidy(&self) -> Result<()> {
        alone!(self);
        let folder = self.store.join("points");
        // One that does not count yet needs its content too. Looked for first, since it can begin to count at any time.
        for entry in fs::read_dir(&folder).into_iter().flatten() {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with("new-") {
                // Unless a crash left it.
                let old = entry.metadata()?.modified()?.elapsed().is_ok_and(|age| age.as_secs() > 3600);
                if !old {
                    return Ok(());
                }
                fs::remove_file(entry.path())?;
            }
        }
        let points = self.numbers()?;
        if points.len() < MANY {
            return Ok(());
        }
        let (mut needed, mut old) = (HashSet::new(), vec![]);
        // One that was cut off can still be finished, which takes the point it was on its way to.
        let half: HashSet<String> = self.points()?.into_iter().filter(|p| p.back && !p.done).filter_map(|p| p.to).collect();
        for (n, id) in points.iter().enumerate() {
            let id = format!("{id:08}");
            let point = self.point(&id)?;
            if n + KEPT < points.len() && (!point.back || point.done) && !half.contains(&id) {
                old.push(id);
            } else if point.missing.is_none() {
                needed.extend(
                    self.files(&id)?.at.into_values().filter_map(|entry| if let Entry::File(id, _) = entry { Some(id) } else { None }),
                );
            }
        }
        needed.extend(self.known().into_values().map(|(_, id)| id));
        for id in old {
            fs::remove_file(folder.join(&id))?;
            fs::remove_file(folder.join(format!("done-{id}"))).ok();
        }
        for part in fs::read_dir(self.store.join("objects"))? {
            let part = part?;
            let start = part.file_name().to_string_lossy().into_owned();
            if start.len() != 2 {
                continue;
            }
            for object in fs::read_dir(part.path())? {
                let object = object?;
                if !needed.contains(&format!("{start}{}", object.file_name().to_string_lossy())) {
                    // Git makes them read-only, which Windows takes to mean that they cannot be deleted.
                    if cfg!(windows) {
                        set_mode(&object.path(), 0o644).ok();
                    }
                    fs::remove_file(object.path()).ok();
                }
            }
        }
        Ok(())
    }
}

/// Everything that was moved, so it can be moved back.
#[derive(Default)]
struct Moves(Vec<(PathBuf, PathBuf, Option<Stamp>)>);

impl Moves {
    /// Out of the copy, into a folder where nobody else puts anything.
    fn go(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        fs::rename(from, to)?;
        self.0.push((from.into(), to.into(), None));
        Ok(())
    }

    /// Into the copy.
    fn put(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        put_new(from, to)?;
        // If it cannot be looked at now, it will not look the same later either.
        let stamp = fs::symlink_metadata(to).as_ref().map(Stamp::of).unwrap_or_default();
        self.0.push((from.into(), to.into(), Some(stamp)));
        Ok(())
    }

    /// Goes on past one that is stuck, so as few as possible are out of place.
    fn back(&mut self) -> Result<()> {
        let mut stuck = Ok(());
        while let Some((from, to, put)) = self.0.pop() {
            let one = || -> Result<()> {
                if let Some(folder) = from.parent() {
                    fs::create_dir_all(folder)?;
                }
                ensure!(look_at(&from)?.is_none(), "something new is there");
                let Some(put) = put else { return Ok(put_new(&to, &from)?) };
                fs::rename(&to, &from)?;
                if !look_at(&from)?.is_some_and(|about| put.moved(&Stamp::of(&about))) {
                    // Somebody has worked in it since. That stays where it was written.
                    put_new(&from, &to)?;
                    bail!("it was changed meanwhile");
                }
                Ok(())
            };
            if let Err(e) = one() {
                stuck = Err(e.context(format!("{}", from.display())));
            }
        }
        stuck
    }
}

/// Moves a file to where nothing may be. A plain move would silently replace what another program put there just now.
fn put_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let link = fs::symlink_metadata(from)?.is_symlink();
    #[cfg(unix)]
    let made = if link { std::os::unix::fs::symlink(fs::read_link(from)?, to) } else { fs::hard_link(from, to) };
    #[cfg(not(unix))]
    let made = if link { Err(std::io::ErrorKind::Unsupported.into()) } else { fs::hard_link(from, to) };
    match made {
        // It is in place. The other name for it is in our own folder and goes with that.
        Ok(()) => {
            // Some versions of Windows do not remove a read-only file, and both names share that.
            #[cfg(windows)]
            if fs::remove_file(from).is_err() {
                let was = mode(&fs::symlink_metadata(from)?);
                set_mode(from, 0o644)?;
                fs::remove_file(from).ok();
                set_mode(to, was)?;
            }
            #[cfg(not(windows))]
            fs::remove_file(from).ok();
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e),
        // Not every disk can give a file two names.
        Err(_) if fs::symlink_metadata(to).is_err() => fs::rename(from, to)?,
        Err(e) => return Err(e),
    }
    Ok(())
}

fn remove_empty(folder: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            remove_empty(&entry.path())?;
        }
    }
    fs::remove_dir(folder)
}

/// A yes to one point and one state of the files.
fn seen(id: &str, now: &Scan) -> String {
    let mut all = DefaultHasher::new();
    (id, &now.files.at, &now.files.head).hash(&mut all);
    for (name, stamp) in &now.stamps {
        (name, stamp).hash(&mut all);
    }
    format!("{:016x}", all.finish())
}

/// Git, ended if nobody waits for it any more.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.kill().ok();
        self.0.wait().ok();
    }
}

impl Running {
    /// `input` is written beside, since Git answers while it reads.
    fn start(mut git: Command, input: Vec<u8>) -> Result<Self> {
        git.stdin(Stdio::piped());
        let mut child = git.spawn().context("Styr could not start Git.")?;
        if let Some(mut stdin) = child.stdin.take() {
            std::thread::spawn(move || stdin.write_all(&input).ok());
        }
        Ok(Self(child))
    }
}

/// What Git answers, and what went wrong if anything did.
fn answer(git: Command, input: Vec<u8>) -> Result<(Vec<u8>, Option<String>)> {
    let mut git = Running::start(git, input)?;
    let (mut out, mut err) = (git.0.stdout.take().context("no answer from Git")?, git.0.stderr.take().context("no answer from Git")?);
    let errors = std::thread::spawn(move || {
        let mut said = vec![];
        err.read_to_end(&mut said).ok();
        String::from_utf8_lossy(&said).trim().to_string()
    });
    let (done, whole) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = vec![];
        done.send(out.read_to_end(&mut said).map(|_| said)).ok();
    });
    // It is ended when this gives up.
    let said = whole.recv_timeout(PATIENCE).context("Git gave no answer.")??;
    let ok = git.0.wait()?.success();
    let error = errors.join().unwrap_or_default();
    // Git only warns about a folder it cannot read, and then the list is not whole.
    let ok = ok && !error.contains("could not open directory");
    Ok((said, (!ok).then(|| if error.is_empty() { "Git failed.".into() } else { format!("Git failed: {error}") })))
}

/// Without the long form that `canonicalize` gives on Windows, which not every program takes.
fn plain(path: &Path) -> PathBuf {
    match path.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(short) => short.strip_prefix(r"UNC\").map_or_else(|| short.into(), |share| format!(r"\\{share}").into()),
        None => path.into(),
    }
}

/// One path in a list of paths. Git reads one with quotes as a string in C.
fn listed(path: &Path) -> std::ffi::OsString {
    let raw = bytes(path.into());
    if !raw.contains(&if cfg!(windows) { b';' } else { b':' }) && !raw.starts_with(b"\"") {
        return path.into();
    }
    let mut quoted = vec![b'"'];
    for b in raw {
        if matches!(b, b'"' | b'\\') {
            quoted.push(b'\\');
        }
        quoted.push(b);
    }
    quoted.push(b'"');
    os(&quoted)
}

#[cfg(unix)]
fn os(bytes: &[u8]) -> std::ffi::OsString {
    <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(bytes).to_owned()
}
#[cfg(unix)]
fn bytes(path: PathBuf) -> Vec<u8> {
    std::os::unix::ffi::OsStringExt::into_vec(path.into_os_string())
}
/// Git for Windows writes every path as UTF-8.
#[cfg(not(unix))]
fn os(bytes: &[u8]) -> std::ffi::OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}
#[cfg(not(unix))]
fn bytes(path: PathBuf) -> Vec<u8> {
    path.to_string_lossy().into_owned().into_bytes()
}

#[cfg(test)]
#[path = "snapshot_test.rs"]
mod tests;
