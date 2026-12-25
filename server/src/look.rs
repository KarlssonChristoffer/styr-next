//! Lets the user look at a file an agent named. Only in the thread's own folder, only while that is trusted, and only ordinary
//! files. A name is followed link by link here rather than by the system, so that one leading out is refused before anything
//! outside is touched. What it led to is held on to and asked where it really is, in case something was swapped in between.
//! Only then is it told about or read.
//!
//! Answers are JSON, pictures too, and never a page: whatever a file holds, nothing in it can run.
use crate::api::App;
use crate::threads::Threads;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path as Route, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{File, Metadata};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use tokio::sync::{Semaphore, SemaphorePermit};

const MOST_TEXT: usize = 1024 * 1024;
const MOST_LINES: usize = 50_000;
const MOST_PICTURE: usize = 10 * 1024 * 1024;
const MOST_NAMES: usize = 200;
const LONGEST_NAME: usize = 4096;
const MOST_LINKS: usize = 16;
/// Steps through folders and links, for one name and for one request. A link can hold thousands.
const MOST_STEPS: usize = 1000;
const MOST_STEPS_AT_ONCE: usize = 10_000;

/// A code that stays the same for windows to go by, and words for the user that may change.
type Why = (&'static str, &'static str);
const REMOTE: Why = ("remote", "Files on another machine cannot be opened here yet.");
const OUTSIDE: Why = ("outside", "Styr only opens files inside this thread's folder.");
const UNTRUSTED: Why = ("untrusted", "You have not marked this folder as trusted.");
const NOT_A_FILE: Why = ("not_a_file", "This is not an ordinary file, so Styr does not open it.");
const UNREADABLE: Why = ("unreadable", "Styr cannot read this file.");

const TOO_MANY: Why = ("too_many", "Too many names at once.");
const MALFORMED: Why = ("malformed", "Styr does not understand this request.");

/// Each holds a whole file in memory, a few times over while it is sent.
static READING: Semaphore = Semaphore::const_new(4);

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/threads/{id}/named", post(named).fallback(malformed))
        .route("/api/threads/{id}/file", get(file).fallback(malformed))
}

/// Instead of the framework's own answers, which are pages of text and can repeat what was sent.
async fn malformed() -> Response {
    refused(MALFORMED)
}

#[derive(Debug, PartialEq)]
enum No {
    Gone,
    Refused(Why),
}
type Got<T> = Result<T, No>;

impl From<std::io::Error> for No {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory => No::Gone,
            _ => No::Refused(UNREADABLE),
        }
    }
}

fn answer(status: StatusCode, body: Value) -> Response {
    let headers = [
        (header::CACHE_CONTROL, "no-store"),
        (header::CONTENT_DISPOSITION, "attachment"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; sandbox"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (status, headers, Json(body)).into_response()
}

fn refused((code, why): (&str, &str)) -> Response {
    answer(StatusCode::BAD_REQUEST, json!({ "error": why, "code": code }))
}

type Turn = Option<SemaphorePermit<'static>>;

/// Does slow reading where it holds up nothing else. The turn lasts as long as the work, also when whoever asked has hung up.
async fn aside<T: Send + 'static>(turn: Turn, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let work = move || {
        let _turn = turn;
        work()
    };
    tokio::task::spawn_blocking(work).await.ok()
}

/// The same, with the thread's folder.
async fn in_folder(app: App, id: &str, turn: Turn, work: impl FnOnce(&Threads, &str) -> Response + Send + 'static) -> Response {
    let live = match app.threads.get(id) {
        Ok(live) => live,
        Err(e) => return refused(("no_thread", &format!("{e:#}"))),
    };
    let cwd = live.lock().await.thread.cwd.clone();
    aside(turn, move || work(&app.threads, &cwd)).await.unwrap_or_else(|| refused(UNREADABLE))
}

#[derive(Deserialize)]
struct Names {
    names: Vec<String>,
}

/// Which of these names are files that can be opened. Reads nothing in them.
async fn named(State(app): State<App>, Route(id): Route<String>, asked: Result<Json<Names>, JsonRejection>) -> Response {
    let Ok(Json(asked)) = asked else { return refused(MALFORMED) };
    if asked.names.len() > MOST_NAMES {
        return refused(TOO_MANY);
    }
    let look = move |threads: &Threads, cwd: &str| {
        let folder = Folder::of(threads, cwd);
        let there = |name: &String| folder.as_ref().is_ok_and(|f| f.find(name).is_ok());
        let found: Vec<String> = asked.names.into_iter().filter(there).collect();
        answer(StatusCode::OK, json!({ "found": found }))
    };
    in_folder(app, &id, None, look).await
}

#[derive(Deserialize)]
struct Asked {
    name: String,
    /// The user has said yes to showing what may be a secret.
    #[serde(default)]
    secret: bool,
    /// Only whether it is there and has changed.
    #[serde(default)]
    facts: bool,
}

async fn file(State(app): State<App>, Route(id): Route<String>, asked: Result<Query<Asked>, QueryRejection>) -> Response {
    let Ok(Query(asked)) = asked else { return refused(MALFORMED) };
    // Whether the file has changed is asked all the time and reads nothing, so it never waits in line.
    let turn = if asked.facts { None } else { READING.acquire().await.ok() };
    let look = move |threads: &Threads, cwd: &str| match Folder::of(threads, cwd).and_then(|f| f.show(&asked)) {
        Ok(shown) => answer(StatusCode::OK, shown),
        Err(No::Gone) => answer(StatusCode::OK, json!({ "kind": "gone" })),
        Err(No::Refused(why)) => refused(why),
    };
    in_folder(app, &id, turn, look).await
}

/// A thread's folder: how the thread writes it, and where it really is.
struct Folder {
    written: String,
    real: PathBuf,
    /// How many steps this request may still take.
    left: Cell<usize>,
}

impl Folder {
    fn of(threads: &Threads, cwd: &str) -> Got<Self> {
        // Before anything else. A remote path can mean something here as well.
        if cwd.starts_with("ssh://") {
            return Err(No::Refused(REMOTE));
        }
        crate::copy::stays_inside(cwd, false).map_err(|_| No::Refused(OUTSIDE))?;
        let real = std::fs::canonicalize(cwd)?;
        // Asked about the place that will be read, not about the name that led there.
        if !real.to_str().is_some_and(|r| threads.trusts(r).unwrap_or(false)) {
            return Err(No::Refused(UNTRUSTED));
        }
        Ok(Self { written: cwd.into(), real, left: Cell::new(MOST_STEPS_AT_ONCE) })
    }

    /// The file with this name, held on to but not opened for reading, and where it is without links.
    fn find(&self, name: &str) -> Got<(File, PathBuf)> {
        let mut left = self.steps(name, cfg!(windows)).ok_or(No::Refused(OUTSIDE))?;
        left.reverse();
        let mut done: Vec<OsString> = Vec::new();
        let mut at = At::root(&self.real)?;
        let (mut links, mut taken) = (0, 0);
        while let Some(step) = left.pop() {
            taken += 1;
            let more = self.left.get().checked_sub(1).filter(|_| taken <= MOST_STEPS);
            self.left.set(more.ok_or(No::Refused(UNREADABLE))?);
            if step == ".." {
                // Only from a link. Every step before it is a real folder, so this is what the system would do.
                done.pop().ok_or(No::Refused(OUTSIDE))?;
                at = at.up(&self.real)?;
                continue;
            }
            let (next, about) = at.step(&step)?;
            // Also says so of a junction on Windows.
            if !about.is_symlink() {
                done.push(step.into());
                at = next;
                continue;
            }
            links += 1;
            let to = at.link(&step)?;
            let to = to.to_str().filter(|_| links <= MOST_LINKS).ok_or(No::Refused(OUTSIDE))?;
            let steps = if absolute(to, cfg!(windows)) {
                done.clear();
                at = At::root(&self.real)?;
                self.steps(to, cfg!(windows))
            } else {
                pieces(to, cfg!(windows))
            };
            left.extend(steps.ok_or(No::Refused(OUTSIDE))?.into_iter().rev());
        }
        let file = self.inside(at.held()?)?;
        let mut path = self.real.clone();
        path.extend(done);
        Ok((file, path))
    }

    /// The same file, if it is an ordinary one that really is in the folder.
    fn inside(&self, file: File) -> Got<File> {
        if !place(&file)?.starts_with(&self.real) {
            return Err(No::Refused(OUTSIDE));
        }
        if file.metadata()?.is_file() { Ok(file) } else { Err(No::Refused(NOT_A_FILE)) }
    }

    /// The way to a name from this folder, or None for one that is not in it. Only looks at the letters.
    fn steps(&self, name: &str, windows: bool) -> Option<Vec<String>> {
        // `\\.\` is how Windows names a device.
        if name.len() > LONGEST_NAME || windows && name.replace('\\', "/").starts_with("//./") {
            return None;
        }
        let steps = if absolute(name, windows) {
            let same = |a: &str, b: &str| if windows { a.to_lowercase() == b.to_lowercase() } else { a == b };
            let whole = split(name, windows);
            [Some(self.written.as_str()), self.real.to_str()].into_iter().flatten().find_map(|folder| {
                let folder = split(folder, windows);
                let inside = whole.len() > folder.len() && folder.iter().zip(&whole).all(|(a, b)| same(a, b));
                inside.then(|| whole[folder.len()..].join("/"))
            })?
        } else {
            name.into()
        };
        let steps = pieces(&steps, windows)?;
        (!steps.is_empty() && !steps.iter().any(|s| s == "..")).then_some(steps)
    }

    fn show(&self, asked: &Asked) -> Got<Value> {
        let (held, path) = self.find(&asked.name)?;
        let about = held.metadata()?;
        let inside = |path: &Path| path.strip_prefix(&self.real).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        // The whole path, since the thread can be in a folder of keys itself. Also what it was asked for as: a link says what it is for.
        let hidden = |path: &Path| may_be_secret(&path.to_string_lossy().replace('\\', "/"));
        let ask = |held: &File| -> Got<bool> { Ok(hidden(Path::new(&asked.name)) || hidden(&path) || hidden(&place(held)?)) };
        if asked.facts {
            return Ok(self.facts(&path, &about, "facts", inside(&path)));
        }
        if !asked.secret && ask(&held)? {
            return Ok(self.facts(&path, &about, "secret", inside(&path)));
        }
        let mut file = to_read(&held)?;
        let mut shown = self.facts(&path, &about, "other", inside(&path));
        let mut bytes = Vec::new();
        // One byte too many tells that there is more, also when the file grows meanwhile.
        (&mut file).take(MOST_TEXT as u64 + 1).read_to_end(&mut bytes)?;
        if let Some(media) = picture(&bytes) {
            let rest = (MOST_PICTURE + 1).saturating_sub(bytes.len());
            if about.len() <= MOST_PICTURE as u64 {
                file.take(rest as u64).read_to_end(&mut bytes)?;
            }
            if about.len() > MOST_PICTURE as u64 || bytes.len() > MOST_PICTURE {
                shown["too_large"] = json!(true);
                shown["limit"] = json!(MOST_PICTURE);
            } else {
                shown["kind"] = json!("picture");
                shown["media"] = json!(media);
                shown["data"] = json!(base64::engine::general_purpose::STANDARD.encode(bytes));
            }
        } else if let Some(text) = text(&bytes) {
            shown["kind"] = json!("text");
            shown["text"] = json!(text.shown);
            let name = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
            shown["markdown"] = json!(["md", "markdown", "mdx"].contains(&name.as_str()));
            shown["shortened"] = json!(text.shortened);
            shown["damaged"] = json!(text.damaged);
        }
        Ok(shown)
    }

    fn facts(&self, path: &Path, about: &Metadata, kind: &str, inside: String) -> Value {
        let changed = about.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
        json!({
            "kind": kind,
            "path": inside,
            "folder": path.parent().and_then(can_show),
            "size": about.len(),
            "modified": changed.as_millis() as i64,
            "stamp": format!("{}-{}", about.len(), changed.as_nanos()),
        })
    }
}

fn absolute(name: &str, windows: bool) -> bool {
    name.starts_with('/') || windows && (name.starts_with('\\') || name.as_bytes().get(1) == Some(&b':'))
}

fn split(name: &str, windows: bool) -> Vec<String> {
    let name = if windows { name.replace('\\', "/") } else { name.into() };
    // The long way to write a path on Windows.
    let name = match name.strip_prefix("//?/").filter(|_| windows) {
        Some(long) => long.strip_prefix("UNC/").unwrap_or(long),
        None => &name,
    };
    name.split('/').filter(|p| !p.is_empty() && *p != ".").map(String::from).collect()
}

/// The parts of a relative path. None if one of them could mean something other than a file or folder with that name.
fn pieces(name: &str, windows: bool) -> Option<Vec<String>> {
    let steps = split(name, windows);
    let fine = |s: &String| !s.contains(|c: char| c.is_control()) && !(windows && s != ".." && special_on_windows(s));
    steps.iter().all(fine).then_some(steps)
}

/// Another stream of a file (`a.txt:b`), a wildcard, a name Windows would shorten, or a device: those exist in every folder.
fn special_on_windows(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_uppercase();
    let port = stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT"));
    name.contains([':', '*', '?', '"', '<', '>', '|'])
        || name.ends_with(['.', ' '])
        || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"].contains(&stem.as_str())
        || port.is_some_and(|p| p.chars().count() == 1 && p.contains(|c: char| c.is_ascii_digit() || "¹²³".contains(c)))
}

/// Whether files with this name often hold keys or passwords. The user is asked once more before such a file is read.
fn may_be_secret(path: &str) -> bool {
    let path = path.to_lowercase();
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", &path));
    // A copy holds the same as the file it was made from.
    let mut name = name.trim_matches(['~', '#']);
    while let Some(whole) = [".bak", ".backup", ".old", ".orig", ".save", ".swp", ".tmp", "~"].iter().find_map(|e| name.strip_suffix(e)) {
        name = whole;
    }
    // server.key.1
    if let Some((whole, _)) = name.rsplit_once('.').filter(|(_, n)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())) {
        name = whole;
    }
    let ends = |all: &[&str]| all.iter().any(|e| name.ends_with(e));
    if ends(&[".example", ".sample", ".template", ".pub"]) {
        return false;
    }
    let bare = name.trim_start_matches('.');
    let (stem, kind) = bare.rsplit_once('.').unwrap_or((bare, ""));
    // Not the code that handles them, such as token.ts.
    let data = ["", "json", "yaml", "yml", "toml", "txt", "ini", "xml", "csv", "properties", "conf", "cfg"].contains(&kind);
    let words = ["credential", "credentials", "secret", "secrets", "password", "passwords", "passwd", "token", "tokens", "creds"];
    let joined: String = stem.chars().filter(|c| c.is_alphanumeric()).collect();
    let known = [
        ".claude.json",
        ".dev.vars",
        ".netrc",
        "_netrc",
        ".npmrc",
        ".yarnrc.yml",
        ".pypirc",
        ".htpasswd",
        ".pgpass",
        ".my.cnf",
        ".mylogin.cnf",
        ".s3cfg",
        ".boto",
        "kubeconfig",
        "auth.json",
        "local.settings.json",
        "wp-config.php",
        ".terraformrc",
    ];
    // Written as one word, also with something between the parts.
    let joint = [
        "serviceaccount",
        "apikey",
        "privatekey",
        "accesskey",
        "deploykey",
        "clientsecret",
        "accesstoken",
        "refreshtoken",
        "authtoken",
        "firebaseadminsdk",
    ];
    let keys = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
    let kinds = [".env", ".pem", ".key", ".p8", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".ppk", ".ovpn", ".tfvars", ".kubeconfig"];
    let kept_in = [".ssh", ".aws", ".gnupg", ".kube", ".docker", ".azure"];
    let folders = format!("/{folders}/");
    name.starts_with(".env")
        || known.contains(&name)
        || keys.iter().any(|k| name.starts_with(k))
        || ends(&kinds)
        || name.contains(".tfstate")
        || data && stem.split(|c: char| !c.is_alphanumeric()).any(|w| words.contains(&w))
        || data && joint.iter().any(|w| joined.contains(w))
        || kept_in.iter().any(|f| folders.contains(&format!("/{f}/")))
        || [".config/gh", ".config/gcloud", ".config/op"].iter().any(|f| folders.contains(&format!("/{f}/")))
        || data && ["secrets", "credentials"].iter().any(|f| folders.contains(&format!("/{f}/")))
        || folders.ends_with("/.git/") && name == "config"
        || folders.ends_with("/.m2/") && name.starts_with("settings")
}

/// The folder, for the button that shows it in the computer's file manager. A Mac would start a folder that is a program, and
/// Windows opens something of its own for a name that ends with an ID.
fn can_show(folder: &Path) -> Option<String> {
    let name = folder.file_name()?.to_str()?;
    if cfg!(target_os = "macos") && folder.extension().is_some() || cfg!(windows) && name.contains(".{") {
        return None;
    }
    let path = folder.to_str()?;
    let share = path.strip_prefix(r"\\?\UNC\").map(|p| format!(r"\\{p}"));
    Some(share.unwrap_or_else(|| path.strip_prefix(r"\\?\").unwrap_or(path).into()))
}

/// Told by how the file begins, so a page with the name of a picture is not one.
fn picture(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

struct Text {
    shown: String,
    /// There is more in the file.
    shortened: bool,
    /// Some of it was not in an encoding Styr knows.
    damaged: bool,
}

/// None for what is not meant to be read as text.
fn text(bytes: &[u8]) -> Option<Text> {
    let mut shortened = bytes.len() > MOST_TEXT;
    let bytes = &bytes[..bytes.len().min(MOST_TEXT)];
    // PowerShell on Windows writes this.
    let wide = |of: fn([u8; 2]) -> u16| {
        let units = bytes[2..].as_chunks::<2>().0.iter().map(|c| of(*c));
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect::<String>()
    };
    let mut shown = if bytes.starts_with(&[0xff, 0xfe]) {
        wide(u16::from_le_bytes)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        wide(u16::from_be_bytes)
    } else {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        // The cut may go through a letter.
        let whole = match std::str::from_utf8(bytes) {
            Err(e) if shortened && e.error_len().is_none() => &bytes[..e.valid_up_to()],
            _ => bytes,
        };
        if whole.starts_with(b"%PDF-") {
            return None;
        }
        String::from_utf8_lossy(whole).into_owned()
    };
    if shown.contains('\0') {
        return None;
    }
    let (mut unknown, mut odd, mut all) = (0, 0, 0);
    for c in shown.chars() {
        all += 1;
        unknown += usize::from(c == char::REPLACEMENT_CHARACTER);
        odd += usize::from(c.is_ascii_control() && !"\t\n\r\x0c\x1b\x08".contains(c));
    }
    if unknown * 10 > all || odd * 50 > all {
        return None;
    }
    if let Some((end, _)) = shown.match_indices('\n').nth(MOST_LINES - 1).filter(|(end, _)| end + 1 < shown.len()) {
        shown.truncate(end + 1);
        shortened = true;
    } else if let Some(end) = shown.rfind('\n').filter(|_| shortened) {
        shown.truncate(end + 1);
    }
    Some(Text { shown: shown.replace("\r\n", "\n"), shortened, damaged: unknown > 0 })
}

/// Where the way to a file has come. On Linux it is the folder itself, which nobody can swap for another one.
#[cfg(target_os = "linux")]
struct At(File);

#[cfg(target_os = "linux")]
impl At {
    fn root(real: &Path) -> Got<Self> {
        let at = Self(hold(real)?);
        if place(&at.0)? == real { Ok(at) } else { Err(No::Refused(OUTSIDE)) }
    }

    /// Goes to what has this name here, also when it is a link.
    fn step(&self, name: &str) -> std::io::Result<(Self, Metadata)> {
        let next = hold(&itself(&self.0).join(name))?;
        let about = next.metadata()?;
        Ok((Self(next), about))
    }

    fn up(&self, real: &Path) -> Got<Self> {
        let (up, _) = self.step("..")?;
        // The folder can have been moved out while it was held.
        if place(&up.0)?.starts_with(real) { Ok(up) } else { Err(No::Refused(OUTSIDE)) }
    }

    fn link(&self, name: &str) -> std::io::Result<PathBuf> {
        std::fs::read_link(itself(&self.0).join(name))
    }

    fn held(self) -> std::io::Result<File> {
        Ok(self.0)
    }
}

/// Where the way to a file has come. Only a path here, so what it led to is checked once more when it is held.
#[cfg(not(target_os = "linux"))]
struct At(PathBuf);

#[cfg(not(target_os = "linux"))]
impl At {
    fn root(real: &Path) -> Got<Self> {
        Ok(Self(real.into()))
    }

    /// Goes to what has this name here, also when it is a link.
    fn step(&self, name: &str) -> std::io::Result<(Self, Metadata)> {
        let next = self.0.join(name);
        let about = std::fs::symlink_metadata(&next)?;
        Ok((Self(next), about))
    }

    fn up(&self, _: &Path) -> Got<Self> {
        self.0.parent().map(|up| Self(up.into())).ok_or(No::Refused(OUTSIDE))
    }

    fn link(&self, name: &str) -> std::io::Result<PathBuf> {
        std::fs::read_link(self.0.join(name))
    }

    fn held(self) -> std::io::Result<File> {
        hold(&self.0)
    }
}

/// The system's own name for something that is held.
#[cfg(target_os = "linux")]
fn itself(file: &File) -> PathBuf {
    format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(file)).into()
}

/// Holds on to what is there without opening it, so a pipe or a device does not notice. Does not follow a link.
#[cfg(target_os = "linux")]
fn hold(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    const O_PATH: i32 = 0o10_000_000;
    const O_NOFOLLOW: i32 = if cfg!(any(target_arch = "aarch64", target_arch = "arm")) { 0o100_000 } else { 0o400_000 };
    File::options().read(true).custom_flags(O_PATH | O_NOFOLLOW).open(path)
}

/// Opens what is held, whatever has its name by now.
#[cfg(target_os = "linux")]
fn to_read(held: &File) -> std::io::Result<File> {
    File::open(itself(held))
}

/// Where something that is held really is, as the system knows it. The same way to write it as `canonicalize`.
#[cfg(target_os = "linux")]
fn place(file: &File) -> std::io::Result<PathBuf> {
    std::fs::read_link(itself(file))
}

/// Opens without waiting for a pipe, and not at all if there is a link anywhere on the way.
#[cfg(target_os = "macos")]
fn hold(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    const O_NONBLOCK: i32 = 0x4;
    const O_NOCTTY: i32 = 0x2_0000;
    // An older system than macOS 11 ignores this. `place` still tells then.
    const O_NOFOLLOW_ANY: i32 = 0x2000_0000;
    File::options().read(true).custom_flags(O_NONBLOCK | O_NOCTTY | O_NOFOLLOW_ANY).open(path)
}

#[cfg(target_os = "macos")]
fn to_read(held: &File) -> std::io::Result<File> {
    held.try_clone()
}

#[cfg(target_os = "macos")]
fn place(file: &File) -> std::io::Result<PathBuf> {
    const F_GETPATH: i32 = 50;
    unsafe extern "C" {
        fn fcntl(file: i32, what: i32, ...) -> i32;
    }
    // MAXPATHLEN, which this call always fills in at most.
    let mut path = [0u8; 1024];
    // SAFETY: the file is open for the whole call, and the buffer has the size the system asks for.
    if unsafe { fcntl(std::os::fd::AsRawFd::as_raw_fd(file), F_GETPATH, path.as_mut_ptr()) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let end = path.iter().position(|b| *b == 0).unwrap_or(path.len());
    Ok(PathBuf::from(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&path[..end])))
}

/// Opens only to ask about it, not to read.
#[cfg(windows)]
fn hold(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_READ_ATTRIBUTES: u32 = 0x80;
    // Without this a folder cannot be opened, and could not be told from a file nobody may read.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    // If a pipe was put there, the one at the other end of it may not act as the user.
    File::options().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).security_qos_flags(0).open(path)
}

/// Opens what is held, whatever has its name by now.
#[cfg(windows)]
fn to_read(held: &File) -> std::io::Result<File> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn ReOpenFile(file: RawHandle, access: u32, share: u32, flags: u32) -> RawHandle;
    }
    const GENERIC_READ: u32 = 0x8000_0000;
    // Others may read, write and delete it meanwhile, as when Rust opens a file.
    const SHARE_ALL: u32 = 7;
    // SAFETY: the file is open for the whole call. The new handle is checked and has no other owner.
    unsafe {
        let file = ReOpenFile(held.as_raw_handle(), GENERIC_READ, SHARE_ALL, 0);
        // INVALID_HANDLE_VALUE
        if file as isize == -1 { Err(std::io::Error::last_os_error()) } else { Ok(File::from_raw_handle(file)) }
    }
}

#[cfg(windows)]
fn place(file: &File) -> std::io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle, io::RawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(file: RawHandle, path: *mut u16, size: u32, flags: u32) -> u32;
    }
    // The longest path there is, with its end.
    let mut path = vec![0u16; 32_768];
    // SAFETY: the file is open for the whole call, which is told how long the buffer is.
    let length = unsafe { GetFinalPathNameByHandleW(file.as_raw_handle(), path.as_mut_ptr(), path.len() as u32, 0) } as usize;
    if length == 0 || length >= path.len() {
        return Err(std::io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&path[..length]).into())
}

/// Without a way to tell where a file is, nothing is opened.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn hold(_: &Path) -> std::io::Result<File> {
    Err(ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn to_read(_: &File) -> std::io::Result<File> {
    Err(ErrorKind::Unsupported.into())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn place(_: &File) -> std::io::Result<PathBuf> {
    Err(ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(written: &str, real: &str) -> Folder {
        Folder { written: written.into(), real: real.into(), left: Cell::new(usize::MAX) }
    }

    /// Checked on every system, since most of this is written on another one.
    #[test]
    fn names_on_windows() {
        let f = folder(r"C:\dev\Styr", r"\\?\C:\dev\Styr");
        for (name, way) in [
            (r"src\main.rs", "src/main.rs"),
            ("src/./main.rs", "src/main.rs"),
            (r"c:\DEV\styr\src\main.rs", "src/main.rs"),
            ("C:/dev/Styr/a b.txt", "a b.txt"),
            (r"\\?\C:\dev\Styr\a.txt", "a.txt"),
            ("console.log", "console.log"),
            ("com10.txt", "com10.txt"),
            (".env", ".env"),
        ] {
            assert_eq!(f.steps(name, true).map(|s| s.join("/")).as_deref(), Some(way), "{name}");
        }
        for name in [
            "a.txt:hidden",
            "a.txt::$DATA",
            "a:b:$DATA",
            "src:x/a.txt",
            "NUL",
            "nul.txt",
            "src/CON",
            "con .txt",
            "Aux.tar.gz",
            "COM1",
            "lpt9.log",
            "COM¹",
            "conin$",
            "CLOCK$",
            "a.txt.",
            "a.txt ",
            "src. /a.txt",
            "a*.txt",
            "a?.txt",
            "a|b",
            "<a>",
            "...",
            r"..\a",
            r"src\..\..\a",
            r"C:\dev\Styrx\a",
            r"C:\dev",
            r"C:\dev\Styr",
            r"C:\dev\Styr\..\a",
            "C:a.txt",
            r"D:\dev\Styr\a",
            r"\dev\Styr\a",
            "/dev/Styr/a",
            r"\\.\C:\dev\Styr\a",
            r"\\.\pipe\x",
            r"\\?\GLOBALROOT\Device\x",
            r"\\host\share\a",
            "//host/share/a",
            r"\\?\UNC\host\share\a",
            r"C:\dev\Styr\a.txt:hidden",
            r"\\?\C:\dev\Styr\NUL",
            "a\u{0}",
            "a\nb",
            "",
        ] {
            assert_eq!(f.steps(name, true), None, "{name:?}");
        }
        let share = folder(r"\\host\share\p", r"\\?\UNC\host\share\p");
        assert_eq!(share.steps(r"\\host\share\p\a.txt", true), Some(vec!["a.txt".to_string()]));
        assert_eq!(share.steps(r"\\host\other\p\a.txt", true), None);
    }

    #[test]
    fn asks_again_for_what_often_holds_secrets() {
        for name in [
            ".env",
            ".env.local",
            "app/prod.env",
            "server.key",
            "cert.pem",
            "home/.ssh/config",
            ".npmrc",
            "credentials.json",
            "secrets.yaml",
            "ID_RSA",
            ".git/config",
            "token",
            "prod_secrets.yml",
            "api-key.txt",
            "a/.kube/cache/x",
            ".env.local.old",
        ] {
            assert!(may_be_secret(name), "{name}");
        }
        for name in [
            ".env.example",
            "src/env.ts",
            "id_rsa.pub",
            "keyboard.rs",
            "token.ts",
            "secret.rs",
            "docs/secrets-policy.md",
            ".gitignore",
            "environment",
            "app/config",
            ".env.example.bak",
            "docker/config.json",
            "src/passwords.ts",
            "settings.json",
        ] {
            assert!(!may_be_secret(name), "{name}");
        }
    }

    #[test]
    fn a_cut_never_breaks_a_letter_or_a_line() {
        let long = format!("{}å", "a".repeat(MOST_TEXT - 1));
        let cut = text(&long.as_bytes()[..MOST_TEXT + 1]).expect("text");
        assert!(cut.shortened && !cut.damaged && cut.shown.len() == MOST_TEXT - 1);
        let whole = text("en\r\ntvå\r\n".as_bytes()).expect("text");
        assert_eq!((whole.shown.as_str(), whole.shortened), ("en\ntvå\n", false));
        assert_eq!(text(b"").map(|t| t.shown).as_deref(), Some(""));
        assert!(text(&(0..=255).cycle().skip(1).take(255).collect::<Vec<u8>>()).is_none());
        assert!(text(b"%PDF-1.7 all letters").is_none());
    }

    /// Whoever asked can hang up while a slow disk still reads. The place is taken until that has ended.
    #[tokio::test]
    async fn a_turn_lasts_as_long_as_the_reading() {
        static LINE: Semaphore = Semaphore::const_new(1);
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (began, begun) = tokio::sync::oneshot::channel();
        let turn = LINE.acquire().await.ok();
        let asked = tokio::spawn(aside(turn, move || {
            began.send(()).expect("someone waits");
            wait.recv().expect("a sign to go on");
        }));
        begun.await.expect("the reading began");
        asked.abort();
        assert!(asked.await.is_err());
        assert_eq!(LINE.available_permits(), 0);
        go.send(()).expect("still reading");
        drop(LINE.acquire().await);
        assert_eq!(LINE.available_permits(), 1);
    }

    /// What is met if something is swapped in while a name is followed.
    #[cfg(unix)]
    #[test]
    fn what_was_put_there_after_the_check_is_not_held() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let up = dir.path().canonicalize()?;
        let real = up.join("project");
        std::fs::create_dir_all(real.join("docs"))?;
        std::fs::write(up.join("a"), "OUTSIDE")?;
        symlink(up.join("a"), real.join("a"))?;
        symlink(&up, real.join("up"))?;
        symlink("/dev/zero", real.join("zero"))?;
        let f = folder("", real.to_str().expect("a name"));
        for name in ["a", "up/a", "zero"] {
            assert!(hold(&real.join(name)).map_err(No::from).and_then(|h| f.inside(h)).is_err(), "{name}");
        }
        assert_eq!(f.inside(hold(&real.join("docs"))?).err(), Some(No::Refused(NOT_A_FILE)));
        Ok(())
    }

    /// One thread swaps a folder for a link to outside, over and over, while the other reads through it.
    #[cfg(unix)]
    #[test]
    fn swapping_a_folder_for_a_link_never_shows_what_is_outside() -> std::io::Result<()> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = tempfile::tempdir()?;
        let up = dir.path().canonicalize()?;
        let real = up.join("project");
        for (at, says) in [(up.join("out"), "OUTSIDE"), (real.join("docs"), "inside")] {
            std::fs::create_dir_all(&at)?;
            std::fs::write(at.join("a"), says)?;
        }
        std::os::unix::fs::symlink(up.join("out"), real.join("link"))?;
        let stop = AtomicBool::new(false);
        let f = folder("", real.to_str().expect("a name"));
        let asked = Asked { name: "docs/a".into(), secret: true, facts: false };
        let (mut read, mut refused) = (0, 0);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !stop.load(Ordering::Relaxed) {
                    for (from, to) in [("docs", "aside"), ("link", "docs"), ("docs", "link"), ("aside", "docs")] {
                        std::fs::rename(real.join(from), real.join(to)).expect("a swap");
                    }
                }
            });
            let since = std::time::Instant::now();
            while since.elapsed() < std::time::Duration::from_secs(2) {
                match f.show(&asked) {
                    Ok(shown) => {
                        assert_eq!(shown["text"], "inside");
                        read += 1;
                    }
                    Err(_) => refused += 1,
                }
            }
            stop.store(true, Ordering::Relaxed);
        });
        assert!(read > 0 && refused > 0, "both must happen: {read} {refused}");
        eprintln!("{read} read, {refused} refused");
        Ok(())
    }

    /// Names made at random from what usually breaks such checks. Whatever is shown must be what the project holds there.
    #[cfg(unix)]
    #[test]
    fn random_names_never_lead_out() -> std::io::Result<()> {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let up = dir.path().canonicalize()?;
        let real = up.join("project");
        std::fs::create_dir_all(real.join("docs/deep"))?;
        for at in ["docs/a", "docs/deep/a", "a"] {
            std::fs::write(real.join(at), "inside")?;
        }
        for at in ["a", "project-two"] {
            std::fs::write(up.join(at), "OUTSIDE")?;
        }
        symlink("..", real.join("up"))?;
        symlink("docs", real.join("in"))?;
        symlink(&up, real.join("far"))?;
        symlink("../../a", real.join("docs/deep/ok"))?;
        symlink("../../../a", real.join("docs/deep/out"))?;
        let whole = real.to_string_lossy().into_owned();
        let above = up.to_string_lossy().into_owned();
        let parts = [
            "a",
            "docs",
            "deep",
            "ok",
            "out",
            "up",
            "in",
            "far",
            "..",
            ".",
            "/",
            "/",
            "/",
            "//",
            "\\",
            "%2e%2e",
            "\u{2024}\u{2024}",
            "\u{ff0f}",
            "\0",
            " ",
            "~",
            "-two",
            "project",
            whole.as_str(),
            above.as_str(),
            "C:",
            ":",
            "NUL",
            "/proc/self/root",
            "file://",
            "etc/passwd",
        ];
        let f = folder(&whole, &whole);
        // Repeatable, and without a package for it (xorshift).
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let mut shown = 0;
        for _ in 0..200_000 {
            let name: String = (0..=next(8)).map(|_| parts[next(parts.len())]).collect();
            if let Ok(found) = f.show(&Asked { name: name.clone(), secret: true, facts: false }) {
                assert_eq!(found["text"], "inside", "{name:?}");
                shown += 1;
            }
        }
        assert!(shown > 500, "the names must hit something too: {shown}");
        eprintln!("{shown} of 200000 names led to a file");
        Ok(())
    }
}
