//! What a thread changed in its folder. Only looks, and only when the window asks or a thread begins.
//!
//! Git never works in the repository's own `.git` folder here. It gets one of Styr's, made for one look and then removed,
//! with a copy of the index and the way to the repository's objects. So the repository's settings are never loaded: no hook,
//! filter, textconv, external diff, fsmonitor or pager from there has a program to run, and Git has nowhere to write or lock
//! in the repository, whatever the agent does there meanwhile.
use crate::copy;
use crate::model::now;
use crate::store::Store;
use crate::threads::Threads;
use crate::trust;
use anyhow::{Context, Result, bail};
use axum::extract::{Path as Named, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime};
use tokio::io::AsyncReadExt;
use tokio::sync::{Semaphore, broadcast};
use tokio::time::Instant;

/// For one whole look. A slow disk or a huge project gives up instead of keeping the computer busy.
const PATIENCE: Duration = Duration::from_secs(15);
/// Files sent to the window, and new files Git does not know that are read at all.
const LISTED: usize = 500;
const NEW: usize = 2000;
/// Files with changes from before that a thread can begin with. With more, its start is not known.
const BEFORE: usize = 5000;
/// Larger files are not compared line by line. Git is told the same.
const LARGE: u64 = 2 * 1024 * 1024;
/// Lines sent to the window, for one file and for all of them, in bytes.
const PATCH: usize = 100_000;
const PATCHES: usize = 4_000_000;
/// The longest list of names and numbers read from Git.
const NAMES: usize = 32 * 1024 * 1024;
/// Up to this size a file from before is compared by its content, else by its size and time.
const HASHED: u64 = 256 * 1024;

/// How a thread's folder was before its agent did anything.
#[derive(Serialize, Deserialize)]
struct Start {
    /// The commit it stood on, or "" without one.
    commit: String,
    at: i64,
    /// It is the thread's own copy, which begins without changes.
    copy: bool,
    /// What differed from the commit already, with a mark of its content.
    before: BTreeMap<String, String>,
}

/// Why nothing can be shown. The words are in app/src/lib/changes.ts.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Why {
    /// Only the folder on this computer can be read without writing where the repository is.
    Ssh,
    /// The separate copy is not made yet.
    Waiting,
    Gone,
    Untrusted,
    NoGit,
    Slow,
    Failed,
}
type Look<T> = Result<T, Why>;

#[derive(Serialize, Default, Debug, Clone)]
struct File {
    path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    old: Option<String>,
    /// new, changed, deleted, renamed, untracked, conflict, project (another repository inside), undone (a change from
    /// before the thread that is no longer there).
    kind: &'static str,
    plus: u64,
    minus: u64,
    /// Not text.
    #[serde(skip_serializing_if = "is_false")]
    binary: bool,
    #[serde(skip_serializing_if = "is_false")]
    large: bool,
    /// It goes through a filter of the repository, which is not run. So its content cannot be compared.
    #[serde(skip_serializing_if = "is_false")]
    filtered: bool,
    /// It had changes before the thread too.
    #[serde(skip_serializing_if = "is_false")]
    mixed: bool,
    /// Whether it can be run as a program was changed, to this.
    #[serde(skip_serializing_if = "Option::is_none")]
    runs: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    patch: Option<String>,
    /// The patch is only its beginning, or was left out since all of them were too much.
    #[serde(skip_serializing_if = "is_false")]
    cut: bool,
}
fn is_false(b: &bool) -> bool {
    !b
}

struct Changes {
    threads: Arc<Threads>,
    /// Beside the database, so nobody else's cleaning takes it away in the middle.
    scratch: PathBuf,
    /// Threads whose start is being looked at now.
    taking: Mutex<HashSet<String>>,
    /// So several windows and threads do not all read the disk at once.
    room: Semaphore,
}

/// The way in, to be put behind the token. Also begins to note how each new thread's folder looks.
pub(crate) fn routes<S: Clone + Send + Sync + 'static>(threads: Arc<Threads>) -> Router<S> {
    let changes = match Changes::new(threads) {
        Ok(changes) => Arc::new(changes),
        Err(e) => {
            // The threads are worth more than this.
            eprintln!("styrd: changes: {e:#}");
            return Router::new();
        }
    };
    tokio::spawn(watch(Arc::downgrade(&changes), changes.threads.listen()));
    Router::new().route("/api/threads/{id}/changes", get(show)).with_state(changes)
}

#[derive(Deserialize)]
struct Wish {
    #[serde(default)]
    lines: bool,
}

/// The request is dropped when the window hangs up, and Git with it.
async fn show(State(changes): State<Arc<Changes>>, Named(id): Named<String>, Query(wish): Query<Wish>) -> Response {
    match changes.of(&id, wish.lines).await {
        Ok(Ok(all)) => Json(all).into_response(),
        Ok(Err(no)) => Json(json!({ "no": no })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({ "error": format!("{e:#}") }))).into_response(),
    }
}

/// Looks at a folder as its thread begins: after the message is saved, and before a model has had the time to answer it.
/// Nothing waits for this. If the agent was faster all the same, the start stays unknown.
async fn watch(changes: Weak<Changes>, mut news: broadcast::Receiver<String>) {
    let mut seen = HashSet::new();
    loop {
        let said = match news.recv().await {
            Ok(said) => said,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        // Most messages are pieces of text.
        if !said.starts_with(r#"{"t":"thread""#) {
            continue;
        }
        let Some(changes) = changes.upgrade() else { return };
        let Ok(news) = serde_json::from_str::<Value>(&said) else { continue };
        let (Some(id), Some(cwd)) = (news["thread"].as_str(), news["data"]["cwd"].as_str()) else { continue };
        // The folder of a copy is known when it is made. Styr's own message about it comes before the agent's first step.
        if news["data"]["copy"] == true {
            continue;
        }
        if cwd.starts_with("ssh://") || !seen.insert(id.to_string()) {
            continue;
        }
        let (id, cwd) = (id.to_string(), cwd.to_string());
        held(&changes.taking).insert(id.clone());
        tokio::spawn(async move {
            if let Err(e) = changes.begin(&id, &cwd).await {
                eprintln!("styrd: changes: {e:#}");
            }
            held(&changes.taking).remove(&id);
        });
    }
}

fn held<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The agent's own copy, by the name Styr gave it. It can also stand in a folder inside it.
fn own_copy(id: &str, cwd: &str) -> bool {
    let slashes = cwd.replace('\\', "/");
    slashes.split_once("/.claude/worktrees/").is_some_and(|(_, rest)| rest.split('/').next() == Some(&copy::name(id)))
}

const NOTHING_DONE: &str = "NOT EXISTS (SELECT 1 FROM items WHERE thread = ?1 AND json_valid(data) AND data ->> 'kind' = 'tool')";

fn start_of(store: &Store, id: &str) -> Result<Option<Start>> {
    let kept: Option<String> = store.db().query_row("SELECT data FROM starts WHERE thread = ?1", [id], |r| r.get(0)).optional()?;
    Ok(kept.and_then(|data| serde_json::from_str(&data).ok()))
}

impl Changes {
    fn new(threads: Arc<Threads>) -> Result<Self> {
        let scratch = {
            let db = threads.store.db();
            db.execute_batch("CREATE TABLE IF NOT EXISTS starts (thread TEXT PRIMARY KEY, data TEXT NOT NULL) WITHOUT ROWID")?;
            let file = db.path().filter(|p| !p.is_empty()).context("no data folder")?;
            Path::new(file).with_file_name("changes")
        };
        // What a crash left. Only one server has this folder.
        std::fs::remove_dir_all(&scratch).ok();
        std::fs::create_dir_all(&scratch)?;
        Ok(Self { threads, scratch, taking: Mutex::default(), room: Semaphore::new(2) })
    }

    async fn begin(&self, id: &str, cwd: &str) -> Result<()> {
        let sql = format!("SELECT {NOTHING_DONE} AND NOT EXISTS (SELECT 1 FROM starts WHERE thread = ?1)");
        if !self.threads.store.db().query_row(&sql, [id], |r| r.get::<_, bool>(0))? {
            return Ok(());
        }
        let at = now();
        // Without a place in line: this must be done before the agent begins.
        let Ok(repo) = Repo::open(self, cwd).await else { return Ok(()) };
        let mut start = Start { commit: repo.head.clone(), at, copy: own_copy(id, cwd), before: BTreeMap::new() };
        if start.copy {
            // An interrupted start may have worked in it.
            start.commit = repo.branch_began(id).await.unwrap_or(start.commit);
        } else {
            let Ok(found) = repo.compare(&repo.head, false).await else { return Ok(()) };
            if found.more_new || found.files.len() > BEFORE {
                return Ok(());
            }
            let Ok(marks) = repo.marks(found.files.into_iter().map(|(name, _)| name).collect()).await else { return Ok(()) };
            start.before = marks;
        }
        let sql = format!("INSERT OR IGNORE INTO starts SELECT ?1, ?2 WHERE {NOTHING_DONE}");
        self.threads.store.db().execute(&sql, params![id, serde_json::to_string(&start)?])?;
        Ok(())
    }

    async fn of(&self, id: &str, lines: bool) -> Result<Look<Value>> {
        let live = self.threads.get(id)?;
        let (cwd, copying) = {
            let live = live.lock().await;
            (live.thread.cwd.clone(), live.thread.copy)
        };
        if cwd.starts_with("ssh://") {
            return Ok(Err(Why::Ssh));
        }
        if copying {
            return Ok(Err(Why::Waiting));
        }
        let end = Instant::now() + PATIENCE;
        while held(&self.taking).contains(id) && Instant::now() < end {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let start = start_of(&self.threads.store, id)?;
        let _place = self.room.acquire().await?;
        Ok(self.look(id, &cwd, start, lines).await)
    }

    async fn look(&self, id: &str, cwd: &str, start: Option<Start>, lines: bool) -> Look<Value> {
        let repo = Repo::open(self, cwd).await?;
        let copy = start.as_ref().map_or_else(|| own_copy(id, cwd), |s| s.copy);
        let commit = match &start {
            Some(start) => Some(start.commit.clone()),
            None if copy => repo.branch_began(id).await,
            None => None,
        };
        let since = if commit.is_none() {
            "commit"
        } else if copy {
            "branch"
        } else {
            "start"
        };
        let commit = commit.unwrap_or_else(|| repo.head.clone());
        let moved = !commit.is_empty()
            && commit != repo.head
            && (repo.head.is_empty() || repo.git(&["merge-base", "--is-ancestor", &commit, &repo.head], None, 0).await?.code == 1);
        let mut found = repo.compare(&commit, true).await?;
        let (mut untouched, mut files) = (0, vec![]);
        let before = start.as_ref().map(|s| &s.before).filter(|b| !b.is_empty());
        if let Some(before) = before {
            let now = repo.marks(before.keys().map(|k| k.clone().into_bytes()).collect()).await?;
            let same = |path: &str| before.get(path).map(|was| now.get(path) == Some(was));
            for (_, file) in &mut found.files {
                let known = [same(&file.path), file.old.as_deref().and_then(same)];
                // A rename the user had made has both its names here.
                let all = known[0].is_some() && (file.old.is_none() || known[1].is_some());
                if all && !known.contains(&Some(false)) {
                    untouched += 1;
                    file.kind = "";
                } else {
                    file.mixed = known.iter().any(Option::is_some);
                }
            }
            let told: HashSet<_> = found.files.iter().flat_map(|(_, f)| [Some(&f.path), f.old.as_ref()]).flatten().collect();
            for path in before.keys().filter(|p| !told.contains(p) && same(p) == Some(false)) {
                files.push(File { path: path.clone(), kind: "undone", ..File::default() });
            }
        }
        files.extend(found.files.into_iter().map(|(_, f)| f).filter(|f| !f.kind.is_empty()));
        files.sort_by(|a, b| a.path.cmp(&b.path));
        repo.filtered(&mut files).await?;
        let total = files.len();
        let counted = |of: fn(&File) -> u64| files.iter().filter(|f| !f.mixed).map(of).sum::<u64>();
        let mut all = json!({ "since": since, "total": total });
        for (key, n) in [("plus", counted(|f| f.plus)), ("minus", counted(|f| f.minus)), ("before", untouched)] {
            all[key] = n.into();
        }
        // The window only knows the files on the list.
        let mixed = files.iter().filter(|f| f.mixed).count();
        if mixed > 0 {
            all["mixed"] = mixed.into();
        }
        files.truncate(LISTED);
        if lines {
            repo.patches(&commit, &mut files).await?;
        }
        all["files"] = json!(files);
        if let Some(start) = &start {
            all["at"] = start.at.into();
        }
        if !commit.is_empty() {
            all["commit"] = commit[..commit.len().min(7)].into();
        }
        for (key, told) in [("moved", moved), ("part", repo.part), ("more_new", found.more_new)] {
            if told {
                all[key] = true.into();
            }
        }
        Ok(all)
    }
}

/// What Git answered. `cut` when it had more to say than was wanted.
struct Said {
    code: i32,
    out: Vec<u8>,
    cut: bool,
}

/// A Git folder of Styr's own. Gone when this is.
struct Own(PathBuf);
impl Drop for Own {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// One look at a repository.
struct Repo<'a> {
    changes: &'a Changes,
    cwd: String,
    /// The top folder of the project.
    top: String,
    /// The thread's folder is only a part of the project.
    part: bool,
    /// Where the repository keeps what all its working copies share.
    common: PathBuf,
    /// The commit it stands on, or "" without one.
    head: String,
    /// The name of a commit without files.
    empty: &'static str,
    own: Option<Own>,
    end: Instant,
}

#[derive(Default)]
struct Found {
    /// With their names as Git wrote them.
    files: Vec<(Vec<u8>, File)>,
    more_new: bool,
}

impl<'a> Repo<'a> {
    async fn open(changes: &'a Changes, cwd: &str) -> Look<Self> {
        let mut repo = Repo {
            changes,
            cwd: cwd.into(),
            top: String::new(),
            part: false,
            common: PathBuf::new(),
            head: String::new(),
            empty: "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
            own: None,
            end: Instant::now() + PATIENCE,
        };
        // These three only read where things are. They run nothing the repository names.
        let ask = ["rev-parse", "--show-toplevel", "--absolute-git-dir", "--git-common-dir", "--show-object-format"];
        let said = repo.git(&ask, None, NAMES).await?;
        let said = String::from_utf8(said.out).map_err(|_| Why::Failed)?;
        let said: Vec<_> = said.lines().collect();
        let [top, git, common, format] = said[..] else { return Err(Why::NoGit) };
        repo.common = Path::new(cwd).join(common);
        repo.head = text(&repo.git(&["rev-parse", "--verify", "--quiet", "HEAD"], None, 1000).await?.out);
        let wanted = "^(core\\.(autocrlf|eol|ignorecase|filemode|symlinks|precomposeunicode|longpaths|trustctime|checkstat|fscache|sparsecheckout))$";
        let settings = repo.git(&["config", "-z", "--get-regexp", wanted], None, NAMES).await?.out;
        let wanted = "^core\\.(excludesfile|attributesfile)$";
        let lists = repo.git(&["config", "-z", "--type=path", "--get-regexp", wanted], None, 100_000).await?.out;
        // The settings can say that the files are somewhere else. Only the approved folder counts.
        let (at, whole) = (trust::name(cwd).ok_or(Why::Gone)?, trust::name(top).ok_or(Why::NoGit)?);
        if !trust::covers(std::slice::from_ref(&whole), &at) {
            return Err(Why::NoGit);
        }
        repo.part = at != whole;
        repo.top = top.into();
        if format == "sha256" {
            repo.empty = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";
        }
        let own = changes.scratch.join(uuid::Uuid::new_v4().simple().to_string());
        let (git, common, head, sha256) = (PathBuf::from(git), repo.common.clone(), repo.head.clone(), format == "sha256");
        let made = tokio::task::spawn_blocking(move || make_own(own, &git, &common, &head, sha256, &settings, &lists));
        repo.own = Some(made.await.map_err(|_| Why::Failed)?.map_err(|_| Why::Failed)?);
        Ok(repo)
    }

    /// Every run of Git goes through here. The folder must be approved right now, not only when the look began.
    async fn git(&self, args: &[&str], input: Option<&Path>, most: usize) -> Look<Said> {
        let mut cmd = Command::new("git");
        cmd.arg("--no-pager").args(args).current_dir(&self.cwd);
        // Nothing that points Git at another repository may come from where Styr was started.
        for (key, _) in std::env::vars_os().filter(|(key, _)| key.to_string_lossy().to_uppercase().starts_with("GIT_")) {
            cmd.env_remove(key);
        }
        // Never lock, fetch or ask.
        cmd.env("GIT_OPTIONAL_LOCKS", "0").env("GIT_NO_LAZY_FETCH", "1").env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C");
        if let Some(Own(own)) = &self.own {
            cmd.env("GIT_DIR", own).env("GIT_WORK_TREE", &self.top).env("GIT_LITERAL_PATHSPECS", "1");
            // The user's own settings can also name programs for the attributes in a repository.
            cmd.env("GIT_CONFIG_NOSYSTEM", "1").env("GIT_ATTR_NOSYSTEM", "1").env("GIT_CONFIG_GLOBAL", own.join("none"));
            cmd.env("HOME", own).env("XDG_CONFIG_HOME", own);
        }
        let stdin = match input {
            Some(file) => std::fs::File::open(file).map_err(|_| Why::Failed)?.into(),
            None => Stdio::null(),
        };
        cmd.stdin(stdin).stdout(Stdio::piped()).stderr(Stdio::null());
        crate::claude::quiet(&mut cmd);
        let (threads, cwd) = (self.changes.threads.clone(), self.cwd.clone());
        // Windows can take seconds to start a program, and the check reads files.
        let start = tokio::task::spawn_blocking(move || {
            if !threads.trusts(&cwd).map_err(|_| Why::Gone)? || copy::stays_inside(&cwd, false).is_err() {
                return Err(Why::Untrusted);
            }
            tokio::process::Command::from(cmd).kill_on_drop(true).spawn().map_err(|_| Why::Failed)
        });
        let work = async {
            let mut child = start.await.map_err(|_| Why::Failed)??;
            let mut out = vec![];
            let mut from = child.stdout.take().ok_or(Why::Failed)?.take(most as u64 + 1);
            from.read_to_end(&mut out).await.map_err(|_| Why::Failed)?;
            if out.len() > most {
                out.truncate(most);
                child.kill().await.ok();
                return Ok(Said { code: 0, out, cut: true });
            }
            let code = child.wait().await.map_err(|_| Why::Failed)?.code().unwrap_or(-1);
            Ok(Said { code, out, cut: false })
        };
        tokio::time::timeout_at(self.end, work).await.map_err(|_| Why::Slow)?
    }

    /// The commit a separate copy's branch was made at, from the first line Git wrote about it. Git forgets it after some months.
    async fn branch_began(&self, id: &str) -> Option<String> {
        let log = self.common.join(format!("logs/refs/heads/worktree-{}", copy::name(id)));
        let first = tokio::task::spawn_blocking(move || small(&log)).await.ok()??;
        let first = String::from_utf8_lossy(&first);
        let mut words = first.lines().next()?.split(' ');
        let (from, to) = (words.next()?, words.next()?);
        let whole = to.len() >= 40 && to.bytes().all(|b| b.is_ascii_hexdigit());
        (whole && from.bytes().all(|b| b == b'0')).then(|| to.into())
    }

    /// Everything that differs from a commit, in the last commit, the index, the files and what Git does not know yet.
    async fn compare(&self, commit: &str, whole: bool) -> Look<Found> {
        let own = &self.own.as_ref().ok_or(Why::Failed)?.0;
        let mut found = Found::default();
        let said = self.git(&["ls-files", "-z", "-o", "--exclude-standard"], None, NAMES).await?;
        if said.code != 0 {
            return Err(Why::Failed);
        }
        let mut new: Vec<&[u8]> = said.out.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
        if said.cut {
            new.pop();
        }
        found.more_new = said.cut || new.len() > NEW;
        new.truncate(NEW);
        // Another repository inside this one ends with a slash, and Git looks no further.
        let (projects, new): (Vec<&[u8]>, Vec<&[u8]>) = new.into_iter().partition(|n| n.ends_with(b"/"));
        if !new.is_empty() {
            // Added to Styr's own index, as empty files, so that Git compares them and finds renames among them.
            let blob = if self.empty.len() == 40 {
                "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
            } else {
                "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
            };
            let part = self.prefix().await?;
            let list: Vec<u8> = new.iter().flat_map(|n| [format!("100644 {blob}\t").as_bytes(), &part, n, b"\0"].concat()).collect();
            let file = own.join("new");
            tokio::fs::write(&file, list).await.map_err(|_| Why::Failed)?;
            if self.git(&["update-index", "-z", "--index-info"], Some(&file), 0).await?.code != 0 {
                return Err(Why::Failed);
            }
        }
        let new: HashSet<&[u8]> = new.into_iter().collect();
        let commit = if commit.is_empty() { self.empty } else { commit };
        let mut args = diff_args(whole);
        args.extend(if whole { &["--raw", "--numstat", "-z"][..] } else { &["--raw", "-z"][..] });
        args.extend([commit, "--", "."]);
        let said = self.git(&args, None, NAMES).await?;
        if said.code != 0 || said.cut {
            return Err(if said.cut { Why::Slow } else { Why::Failed });
        }
        found.files = files(&said.out, &new).ok_or(Why::Failed)?;
        found.files.extend(projects.into_iter().map(|n| (n.to_vec(), File { path: lossy(n), kind: "project", ..File::default() })));
        if whole {
            // Compared with a commit, Git does not say which files wait for somebody to settle a conflict.
            let said = self.git(&["ls-files", "-z", "-u"], None, NAMES).await?;
            let open: HashSet<&[u8]> = said.out.split(|b| *b == 0).filter_map(|l| l.splitn(2, |b| *b == b'\t').nth(1)).collect();
            for (_, file) in found.files.iter_mut().filter(|(name, _)| open.contains(name.as_slice())) {
                file.kind = "conflict";
            }
            let cwd = PathBuf::from(&self.cwd);
            let look = tokio::task::spawn_blocking(move || {
                for (name, file) in found.files.iter_mut().filter(|(_, f)| f.binary) {
                    file.large = std::fs::symlink_metadata(cwd.join(real(name))).is_ok_and(|m| m.len() > LARGE);
                }
                found
            });
            found = look.await.map_err(|_| Why::Failed)?;
        }
        Ok(found)
    }

    /// The way from the top of the project to the thread's folder, as the index has it.
    async fn prefix(&self) -> Look<Vec<u8>> {
        if !self.part {
            return Ok(vec![]);
        }
        let mut way = self.git(&["rev-parse", "--show-prefix"], None, 100_000).await?.out;
        way.pop();
        Ok(way)
    }

    /// A mark of the content of each file now. A file that is not there has one too.
    async fn marks(&self, names: Vec<Vec<u8>>) -> Look<BTreeMap<String, String>> {
        let (cwd, end) = (PathBuf::from(&self.cwd), self.end);
        let look = tokio::task::spawn_blocking(move || {
            let mut marks = BTreeMap::new();
            for name in names {
                if Instant::now() > end {
                    return Err(Why::Slow);
                }
                marks.insert(lossy(&name), mark(&cwd.join(real(&name))));
            }
            Ok(marks)
        });
        look.await.map_err(|_| Why::Failed)?
    }

    /// Finds files that Git would send through a filter. Without it a comparison would say that everything changed.
    async fn filtered(&self, files: &mut [File]) -> Look<()> {
        if files.is_empty() {
            return Ok(());
        }
        let own = &self.own.as_ref().ok_or(Why::Failed)?.0;
        let list = own.join("names");
        let names: String = files.iter().map(|f| format!("{}\0", f.path)).collect();
        tokio::fs::write(&list, names).await.map_err(|_| Why::Failed)?;
        let said = self.git(&["check-attr", "-z", "--stdin", "filter"], Some(&list), NAMES).await?;
        let said: Vec<_> = said.out.split(|b| *b == 0).collect();
        let named = |v: &[u8]| !matches!(v, b"unspecified" | b"unset" | b"set" | b"");
        let through: HashSet<String> = said.chunks_exact(3).filter(|c| named(c[2])).map(|c| lossy(c[0])).collect();
        for file in files.iter_mut().filter(|f| through.contains(&f.path)) {
            (file.filtered, file.binary, file.plus, file.minus) = (true, false, 0, 0);
        }
        Ok(())
    }

    async fn patches(&self, commit: &str, files: &mut [File]) -> Look<()> {
        let commit = if commit.is_empty() { self.empty } else { commit };
        let mut args = diff_args(true);
        args.extend(["-p", commit, "--", "."]);
        let said = self.git(&args, None, PATCHES).await?;
        if said.code != 0 {
            return Err(Why::Failed);
        }
        let mut patches = patches(&said.out);
        for file in files.iter_mut().filter(|f| !f.filtered && !f.binary && f.kind != "undone") {
            match patches.remove(&file.path) {
                Some((patch, cut)) => (file.patch, file.cut) = (Some(patch), cut),
                None => file.cut = said.cut && file.plus + file.minus > 0,
            }
        }
        Ok(())
    }
}

fn diff_args(renames: bool) -> Vec<&'static str> {
    // A project inside another is only compared by its commit: to look further, Git would load that one's settings.
    let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--relative", "--ignore-submodules=dirty"];
    args.extend(if renames { &["-M", "-l500"][..] } else { &["--no-renames"][..] });
    args
}

fn text(out: &[u8]) -> String {
    String::from_utf8_lossy(out).trim().into()
}
fn lossy(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into()
}
#[cfg(unix)]
fn real(name: &[u8]) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(name.to_vec())
}
#[cfg(not(unix))]
fn real(name: &[u8]) -> OsString {
    lossy(name).into()
}

/// A file of settings, if it is an ordinary one.
fn small(path: &Path) -> Option<Vec<u8>> {
    let about = std::fs::metadata(path).ok()?;
    if !about.is_file() || about.len() > 4 * 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok()
}

fn mark(path: &Path) -> String {
    let Ok(about) = std::fs::symlink_metadata(path) else { return "gone".into() };
    if about.is_symlink() {
        return format!("link {}", std::fs::read_link(path).unwrap_or_default().display());
    }
    if !about.is_file() {
        return "folder".into();
    }
    let mut content = vec![];
    let read = || std::fs::File::open(path)?.take(HASHED).read_to_end(&mut content);
    if about.len() <= HASHED && { read }().is_ok() {
        // FNV-1a. It stays the same in every version of Styr, which the one in `std` does not promise.
        let sum = content.iter().fold(0xcbf2_9ce4_8422_2325_u64, |sum, b| (sum ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
        return format!("{} {sum:x}", content.len());
    }
    let time = about.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).unwrap_or_default();
    format!("{} at {}", about.len(), time.as_nanos())
}

fn bytes(hex: &str) -> Option<Vec<u8>> {
    let pairs = hex.as_bytes().chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok());
    pairs.collect::<Option<Vec<_>>>().filter(|b| b.len() >= 20)
}

/// Makes the folder Git works in instead of the repository's.
fn make_own(own: PathBuf, git: &Path, common: &Path, head: &str, sha256: bool, settings: &[u8], lists: &[u8]) -> Result<Own> {
    let own = Own(own);
    let dir = &own.0;
    for part in ["objects/info", "refs", "info", "git"] {
        std::fs::create_dir_all(dir.join(part))?;
    }
    let mut config = format!("[core]\n\tbare = false\n\tbigFileThreshold = {LARGE}\n");
    for setting in String::from_utf8_lossy(settings).split('\0') {
        let (key, value) = setting.split_once('\n').unwrap_or((setting, "true"));
        // Only plain words, so nothing here can become a setting of another name.
        if let Some(key) = key.strip_prefix("core.").filter(|k| k.bytes().all(|b| b.is_ascii_alphanumeric()))
            && !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            config += &format!("\t{key} = {value}\n");
        }
    }
    config += &format!("\trepositoryFormatVersion = {}\n", u8::from(sha256));
    if sha256 {
        config += "[extensions]\n\tobjectFormat = sha256\n";
    }
    std::fs::write(dir.join("config"), config)?;
    std::fs::write(dir.join("HEAD"), if head.is_empty() { "ref: refs/heads/none" } else { head })?;
    let objects = common.join("objects").canonicalize()?;
    let objects = objects.to_str().context("a path Git can read")?.trim_start_matches(r"\\?\").replace('\\', "/");
    if objects.contains('\n') {
        bail!("a path Git can read");
    }
    std::fs::write(dir.join("objects/info/alternates"), objects + "\n")?;
    // What the user has said about files everywhere, in a file of their choice or in the usual place.
    let lists = String::from_utf8_lossy(lists);
    let everywhere = |setting: &str, usual: &str| {
        let chosen = lists.split('\0').filter_map(|l| l.split_once('\n')).rfind(|(key, _)| *key == setting);
        let file = chosen.map(|(_, file)| PathBuf::from(file)).or_else(|| {
            let set = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
            Some(set.or_else(|| Some(std::env::home_dir()?.join(".config")))?.join("git").join(usual))
        });
        file.and_then(|f| small(&f)).unwrap_or_default()
    };
    // Then what this repository does. Later lines win, as in Git.
    let mut exclude = everywhere("core.excludesfile", "ignore");
    exclude.push(b'\n');
    exclude.extend(small(&common.join("info/exclude")).unwrap_or_default());
    std::fs::write(dir.join("info/exclude"), exclude)?;
    // The project's own `.gitattributes` go before the user's and after the repository's, so each stays in its place. They only
    // name filters. What a filter runs is in the settings, which are not here.
    std::fs::write(dir.join("info/attributes"), small(&common.join("info/attributes")).unwrap_or_default())?;
    std::fs::write(dir.join("git/attributes"), everywhere("core.attributesfile", "attributes"))?;
    let index = git.join("index");
    if let Ok(about) = std::fs::metadata(&index)
        && about.is_file()
    {
        // Git takes a file changed at the same time as the index for unsure. The copy must not look newer.
        let mut to = std::fs::File::create(dir.join("index"))?;
        std::io::copy(&mut std::fs::File::open(&index)?, &mut to)?;
        to.set_modified(about.modified()?)?;
        // An index can be in two parts. The first then has the name of the other, which is what it holds.
        for entry in std::fs::read_dir(git)?.flatten() {
            let name = entry.file_name();
            let Some(sum) = name.to_str().and_then(|n| n.strip_prefix("sharedindex.")).and_then(bytes) else { continue };
            if std::fs::read(&index)?.windows(sum.len()).any(|w| w == sum) {
                std::fs::copy(entry.path(), dir.join(&name))?;
            }
        }
    }
    Ok(own)
}

/// Reads `--raw --numstat -z`: first every file with its kind, then every file with its lines.
fn files(said: &[u8], new: &HashSet<&[u8]>) -> Option<Vec<(Vec<u8>, File)>> {
    let mut words = said.split(|b| *b == 0).filter(|w| !w.is_empty()).peekable();
    let mut all: Vec<(Vec<u8>, File)> = vec![];
    let mut at = HashMap::new();
    while let Some(about) = words.next_if(|w| w.starts_with(b":")) {
        let about = std::str::from_utf8(about).ok()?;
        let about: Vec<_> = about[1..].split(' ').collect();
        let [was, is, _, _, how] = about[..] else { return None };
        let mut name = words.next()?;
        let mut file = File { path: lossy(name), ..File::default() };
        file.kind = match how.as_bytes().first()? {
            b'A' if new.contains(name) => "untracked",
            b'A' => "new",
            b'D' => "deleted",
            b'R' => {
                name = words.next()?;
                file.old = Some(std::mem::replace(&mut file.path, lossy(name)));
                "renamed"
            }
            _ => "changed",
        };
        file.runs = match (was, is) {
            ("100644", "100755") => Some(true),
            ("100755", "100644") => Some(false),
            _ => None,
        };
        at.insert(name, all.len());
        all.push((name.to_vec(), file));
    }
    while let Some(about) = words.next() {
        let mut parts = about.splitn(3, |b| *b == b'\t');
        let (plus, minus, mut name) = (parts.next()?, parts.next()?, parts.next()?);
        if name.is_empty() {
            words.next()?;
            name = words.next()?;
        }
        let Some((_, file)) = at.get(name).map(|n| &mut all[*n]) else { continue };
        let number = |n: &[u8]| std::str::from_utf8(n).ok()?.parse().ok();
        match (number(plus), number(minus)) {
            (Some(plus), Some(minus)) => (file.plus, file.minus) = (plus, minus),
            _ => file.binary = true,
        }
    }
    Some(all)
}

/// The lines of each file from `-p`, by its name now. Content always begins with a sign, so only Git can write the other lines.
fn patches(said: &[u8]) -> HashMap<String, (String, bool)> {
    let mut all: HashMap<String, (String, bool)> = HashMap::new();
    let (mut from, mut name, mut inside) = (None, None, false);
    for line in said.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"diff --git ") {
            (from, name, inside) = (None, None, false);
        } else if !inside && line.starts_with(b"--- ") {
            from = side(&line[4..], b"a/");
        } else if !inside && line.starts_with(b"+++ ") {
            name = side(&line[4..], b"b/").or(from.take());
        } else if line.starts_with(b"@@ ") || inside {
            inside = true;
            let Some(name) = &name else { continue };
            let (patch, cut) = all.entry(name.clone()).or_default();
            let line = String::from_utf8_lossy(line);
            // The last line can be only half read. Then all of them are too many, and it is left out.
            if *cut || patch.len() + line.len() > PATCH || !line.ends_with('\n') {
                *cut = true;
            } else {
                patch.push_str(&line);
            }
        }
    }
    all
}

/// A name after `---` or `+++`. None for no file.
fn side(name: &[u8], before: &[u8]) -> Option<String> {
    let name = name.strip_suffix(b"\n").unwrap_or(name);
    // Git ends a name that has spaces in it with a tab.
    let name = name.strip_suffix(b"\t").unwrap_or(name);
    let name = match name.strip_prefix(b"\"") {
        Some(quoted) => unquote(quoted.strip_suffix(b"\"")?)?,
        None => name.to_vec(),
    };
    name.strip_prefix(before).map(lossy)
}

/// Git writes names with unusual letters as C does.
fn unquote(name: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    let mut rest = name.iter().copied();
    while let Some(b) = rest.next() {
        if b != b'\\' {
            out.push(b);
            continue;
        }
        out.push(match rest.next()? {
            b'a' => 7,
            b'b' => 8,
            b't' => b'\t',
            b'n' => b'\n',
            b'v' => 11,
            b'f' => 12,
            b'r' => b'\r',
            first @ b'0'..=b'3' => {
                let next = |rest: &mut dyn Iterator<Item = u8>| rest.next()?.checked_sub(b'0').filter(|n| *n < 8);
                (first - b'0') * 64 + next(&mut rest)? * 8 + next(&mut rest)?
            }
            other => other,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The time is for the whole look, so nothing that comes after it is up may begin or go on.
    #[tokio::test]
    async fn a_look_ends_when_its_time_is_up() {
        let home = tempfile::TempDir::new().unwrap();
        let dir = home.path().join("project");
        std::fs::create_dir(&dir).unwrap();
        assert!(Command::new("git").args(["init", "-q"]).current_dir(&dir).status().unwrap().success());
        std::fs::write(dir.join("a.txt"), "a\n").unwrap();
        let cwd = dir.to_str().unwrap();
        let threads = Threads::new(Store::open(&home.path().join("styr.db")).unwrap()).unwrap();
        threads.trust(cwd).unwrap();
        let changes = Changes::new(threads).unwrap();
        let mut repo = Repo::open(&changes, cwd).await.unwrap();
        assert_eq!(repo.compare("", true).await.unwrap().files.len(), 1);
        repo.end = Instant::now();
        assert_eq!(repo.compare("", true).await.err(), Some(Why::Slow));
        assert_eq!(repo.marks(vec![b"a.txt".to_vec()]).await.err(), Some(Why::Slow));
        drop(repo);
        assert_eq!(std::fs::read_dir(&changes.scratch).unwrap().count(), 0);
    }
}
