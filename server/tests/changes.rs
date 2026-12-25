//! What a thread changed, asked for as the window does, with real Git and the pretend agent. The tests make the changes
//! themselves once the agent has started, or let it make them with "skriv filer".
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use styrd::{api, store::Store, threads::Threads};
use tempfile::TempDir;

const TOKEN: &str = "0123456789012345678901234567890123456789012345678901234567890123";

struct Styr {
    _home: TempDir,
    dir: PathBuf,
    base: String,
    http: reqwest::Client,
    threads: Arc<Threads>,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let fixed =
        ["-c", "user.name=T", "-c", "user.email=t@example.invalid", "-c", "core.autocrlf=false", "-c", "protocol.file.allow=always"];
    let out = std::process::Command::new("git").args(fixed).args(args).current_dir(dir).output().expect("git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().into()
}
fn put(dir: &Path, name: &str, text: impl AsRef<[u8]>) {
    let at = dir.join(name);
    std::fs::create_dir_all(at.parent().expect("a parent")).expect("a folder");
    std::fs::write(at, text).expect("a file");
}

impl Styr {
    /// A project with one commit, trusted, and the server.
    async fn start() -> Self {
        let home = TempDir::new().expect("a folder");
        let dir = home.path().join("project");
        std::fs::create_dir(&dir).expect("a project");
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["config", "core.autocrlf", "false"]);
        put(&dir, "a.txt", "one\ntwo\nthree\n");
        put(&dir, "b.txt", "b\n");
        put(&dir, "gone.txt", "gone\n");
        put(&dir, "old name.txt", "a file\nthat keeps\nall its words\n");
        put(&dir, ".gitignore", ".claude/\nignored\n");
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-qm", "Start"]);
        Self::serve(home, dir).await
    }

    async fn serve(home: TempDir, dir: PathBuf) -> Self {
        unsafe { std::env::set_var("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude")) };
        let threads = Threads::new(Store::open(&home.path().join("styr.db")).unwrap()).unwrap();
        threads.trust(dir.to_str().unwrap()).unwrap();
        let mut styr = Self { _home: home, dir, base: String::new(), http: reqwest::Client::new(), threads };
        styr.open().await;
        styr
    }

    async fn open(&mut self) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let app = api::App { threads: self.threads.clone(), token: TOKEN.into(), port, dev: None, quit: Default::default() };
        tokio::spawn(async move { axum::serve(listener, api::router(app)).await.unwrap() });
        self.base = format!("http://127.0.0.1:{port}");
    }

    async fn begin(&self, text: &str, copy: bool) -> String {
        let body = json!({ "cwd": self.dir, "text": text, "copy": copy, "uuid": uuid::Uuid::new_v4().to_string() });
        let r = self.http.post(format!("{}/api/threads", self.base)).bearer_auth(TOKEN).json(&body).send().await.unwrap();
        let body: Value = r.json().await.unwrap();
        let id: String = body["id"].as_str().unwrap_or_else(|| panic!("{body}")).into();
        self.done(&id).await;
        id
    }

    async fn done(&self, id: &str) {
        for _ in 0..400 {
            let all = self.threads.list().await;
            let thread = all.iter().find(|t| t.id == id).unwrap();
            let ended = self.threads.read(id).await.unwrap().1.last().is_some_and(|i| json!(i)["kind"] == "turn");
            if ended && json!(thread.state) == "idle" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("never done");
    }

    async fn changes(&self, id: &str) -> Value {
        let r = self.http.get(format!("{}/api/threads/{id}/changes?lines=true", self.base)).bearer_auth(TOKEN).send().await.unwrap();
        assert_eq!(r.status().as_u16(), 200);
        r.json().await.unwrap()
    }

    /// A thread in the folder itself, whose agent has started and touched nothing.
    async fn in_folder(&self) -> String {
        let id = self.begin("hej", false).await;
        for _ in 0..400 {
            if self.changes(&id).await["since"] == "start" {
                return id;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the start was never saved: {:#}", self.changes(&id).await);
    }
}

fn file<'a>(all: &'a Value, path: &str) -> &'a Value {
    all["files"].as_array().unwrap().iter().find(|f| f["path"] == path).unwrap_or_else(|| panic!("no {path} in {all:#}"))
}
fn paths(all: &Value) -> Vec<&str> {
    all["files"].as_array().unwrap_or_else(|| panic!("{all:#}")).iter().map(|f| f["path"].as_str().unwrap()).collect()
}
/// Everything in a folder with its content and time.
#[cfg(unix)]
fn everything(dir: &Path) -> Vec<(PathBuf, std::time::SystemTime, Vec<u8>)> {
    let mut all = vec![];
    for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        let about = std::fs::symlink_metadata(entry.path()).unwrap();
        if about.is_dir() {
            all.push((entry.path(), about.modified().unwrap(), vec![]));
            all.extend(everything(&entry.path()));
        } else {
            all.push((entry.path(), about.modified().unwrap(), std::fs::read(entry.path()).unwrap_or_default()));
        }
    }
    all.sort();
    all
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_kind_of_change_has_an_entry_with_its_lines() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    assert_eq!(styr.changes(&t).await["total"], 0);
    put(&styr.dir, "a.txt", "one\n2\nthree\nfour\n");
    std::fs::remove_file(styr.dir.join("gone.txt")).unwrap();
    std::fs::rename(styr.dir.join("old name.txt"), styr.dir.join("new name.txt")).unwrap();
    put(&styr.dir, "sub/new.txt", "hello\n");
    put(&styr.dir, "added.txt", "added\n");
    git(&styr.dir, &["add", "added.txt"]);
    put(&styr.dir, "logo.png", b"\x89PNG\0\0");
    put(&styr.dir, "data.bin", b"\0\x01\x02");
    put(&styr.dir, "empty.txt", "");
    put(&styr.dir, "ignored", "not told");
    let all = styr.changes(&t).await;
    let names = ["a.txt", "added.txt", "data.bin", "empty.txt", "gone.txt", "logo.png", "new name.txt", "sub/new.txt"];
    assert_eq!(paths(&all), names);
    assert_eq!((&all["total"], &all["plus"], &all["minus"]), (&json!(8), &json!(4), &json!(2)));
    let a = file(&all, "a.txt");
    assert_eq!((&a["kind"], &a["plus"], &a["minus"]), (&json!("changed"), &json!(2), &json!(1)));
    assert_eq!(a["patch"], "@@ -1,3 +1,4 @@\n one\n-two\n+2\n three\n+four\n");
    assert_eq!(file(&all, "gone.txt")["kind"], "deleted");
    assert_eq!(file(&all, "gone.txt")["patch"], "@@ -1 +0,0 @@\n-gone\n");
    let moved = file(&all, "new name.txt");
    assert_eq!((&moved["kind"], &moved["old"], &moved["plus"]), (&json!("renamed"), &json!("old name.txt"), &json!(0)));
    assert_eq!(file(&all, "sub/new.txt")["kind"], "untracked");
    assert_eq!(file(&all, "sub/new.txt")["patch"], "@@ -0,0 +1 @@\n+hello\n");
    assert_eq!(file(&all, "added.txt")["kind"], "new");
    assert_eq!(file(&all, "logo.png")["binary"], true);
    assert_eq!(file(&all, "data.bin")["binary"], true);
    assert!(file(&all, "data.bin")["patch"].is_null());
    assert!(file(&all, "empty.txt")["binary"].is_null());

    // Without `lines` only what the quiet line needs is read.
    let r = styr.http.get(format!("{}/api/threads/{t}/changes", styr.base)).bearer_auth(TOKEN).send().await.unwrap();
    let short: Value = r.json().await.unwrap();
    assert_eq!(short["total"], 8);
    assert!(file(&short, "a.txt")["patch"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_was_changed_before_the_thread_is_not_claimed() {
    let styr = Styr::start().await;
    put(&styr.dir, "a.txt", "one\ntwo\nthree\nmine\n");
    put(&styr.dir, "b.txt", "my b\n");
    put(&styr.dir, "notes.txt", "my notes\n");
    put(&styr.dir, "wip.txt", "my work\n");
    std::fs::remove_file(styr.dir.join("gone.txt")).unwrap();
    let t = styr.in_folder().await;
    let all = styr.changes(&t).await;
    assert_eq!((&all["total"], &all["before"]), (&json!(0), &json!(5)), "{all:#}");

    put(&styr.dir, "agent.txt", "work\n");
    put(&styr.dir, "a.txt", "one\ntwo\nthree\nmine\nagent\n");
    git(&styr.dir, &["checkout", "-q", "b.txt"]);
    std::fs::remove_file(styr.dir.join("wip.txt")).unwrap();
    // The same words written again, as `git stash` and back does, change nothing.
    put(&styr.dir, "notes.txt", "my notes\n");
    let all = styr.changes(&t).await;
    assert_eq!(paths(&all), ["a.txt", "agent.txt", "b.txt", "wip.txt"]);
    assert_eq!(all["before"], 2);
    assert_eq!(file(&all, "a.txt")["mixed"], true, "it had changes already");
    assert_eq!(all["plus"], 1, "lines that may be from before are not in the sum");
    for lost in ["b.txt", "wip.txt"] {
        assert_eq!(file(&all, lost)["kind"], "undone", "work from before that is no longer there");
    }

    assert_eq!(all["lost"], 2);

    // Committing it moves nothing to the thread, and hides nothing the thread did. Git only knows the second it was made.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    git(&styr.dir, &["add", "-A"]);
    git(&styr.dir, &["commit", "-qm", "All of it"]);
    let after = styr.changes(&t).await;
    assert_eq!(paths(&after), ["a.txt", "agent.txt", "b.txt", "wip.txt"]);
    assert_eq!(after["before"], 2);
    assert!(after["moved"].is_null());
    git(&styr.dir, &["checkout", "-q", "--orphan", "other"]);
    git(&styr.dir, &["commit", "-qm", "Another history"]);
    assert_eq!(styr.changes(&t).await["moved"], true);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_separate_copy_is_compared_with_where_its_branch_began() {
    let styr = Styr::start().await;
    put(&styr.dir, "a.txt", "mine, in the project\n");
    let t = styr.begin("hej", true).await;
    let copy = PathBuf::from(styr.threads.list().await[0].cwd.clone());
    assert_ne!(copy, styr.dir);
    let began = git(&copy, &["rev-parse", "HEAD"]);
    put(&copy, "b.txt", "committed\n");
    git(&copy, &["commit", "-qam", "Work"]);
    git(&copy, &["switch", "-qc", "another-name"]);
    put(&copy, "c.txt", "not committed\n");
    // The project goes on.
    git(&styr.dir, &["commit", "-qam", "Mine"]);
    let all = styr.changes(&t).await;
    assert_eq!(all["since"], "branch");
    assert_eq!(all["commit"], began[..7]);
    assert_eq!(paths(&all), ["b.txt", "c.txt"]);
    assert_eq!((&all["plus"], &all["minus"]), (&json!(2), &json!(1)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_start_is_told_and_never_made_up_later() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join("project");
    std::fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-q"]);
    put(&dir, "a.txt", "a\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "Start"]);
    // As from a version that did not look: the agent has used tools before anyone listens.
    let mut styr = Styr::serve(home, dir).await;
    let listening = std::mem::replace(&mut styr.threads, {
        let other = styr._home.path().join("older.db");
        let threads = Threads::new(Store::open(&other).unwrap()).unwrap();
        threads.trust(styr.dir.to_str().unwrap()).unwrap();
        threads
    });
    drop(listening);
    let cwd = styr.dir.to_str().unwrap();
    let uuid = uuid::Uuid::new_v4().to_string();
    let t = styr.threads.begin(cwd, None, None, false, &uuid, "verktyg", vec![]).await.unwrap();
    styr.done(&t).await;
    put(&styr.dir, "a.txt", "b\n");
    styr.open().await;
    let all = styr.changes(&t).await;
    assert_eq!((&all["since"], &all["total"]), (&json!("commit"), &json!(1)));
    styr.threads.send(&t, &uuid::Uuid::new_v4().to_string(), "hej", vec![]).await.unwrap();
    styr.done(&t).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(styr.changes(&t).await["since"], "commit");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_the_agent_writes_right_away_is_its_own() {
    let styr = Styr::start().await;
    put(&styr.dir, "mine.txt", "mine\n");
    let t = styr.begin("skriv filer", false).await;
    let all = styr.changes(&t).await;
    assert_eq!((&all["since"], &all["before"]), (&json!("start"), &json!(1)), "{all:#}");
    assert!(all["total"].as_u64().unwrap() > 2 && !paths(&all).contains(&"mine.txt"));
}

/// Programs a repository can name for Git to run. Each would leave a file.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_from_the_repository_runs_and_nothing_in_it_is_written() {
    use std::os::unix::fs::PermissionsExt;
    let styr = Styr::start().await;
    let ran = styr.dir.parent().unwrap().join("ran");
    std::fs::create_dir(&ran).unwrap();
    let trap = |name: &str| {
        let at = styr.dir.parent().unwrap().join(format!("trap-{name}"));
        std::fs::write(&at, format!("#!/bin/sh\ntouch '{}/{name}'\ncat\n", ran.display())).unwrap();
        std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        at.to_str().unwrap().to_string()
    };
    // A project within the project, with traps of its own.
    let inner = styr.dir.parent().unwrap().join("inner");
    std::fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    put(&inner, "x", "x\n");
    git(&inner, &["add", "-A"]);
    git(&inner, &["commit", "-qm", "Inner"]);
    git(&styr.dir, &["submodule", "--quiet", "add", inner.to_str().unwrap(), "inner"]);
    put(&styr.dir, ".gitattributes", "*.txt filter=evil diff=evil merge=evil\n");
    git(&styr.dir, &["add", "-A"]);
    git(&styr.dir, &["commit", "-qm", "Attributes"]);
    let t = styr.in_folder().await;

    for (key, name) in [
        ("filter.evil.clean", "clean"),
        ("filter.evil.smudge", "smudge"),
        ("filter.evil.process", "process"),
        ("diff.evil.textconv", "textconv"),
        ("diff.evil.command", "command"),
        ("diff.external", "external"),
        ("core.fsmonitor", "fsmonitor"),
        ("core.pager", "pager"),
        ("pager.diff", "pager-diff"),
        ("core.sshCommand", "ssh"),
        ("core.alternateRefsCommand", "refs"),
        ("gpg.program", "gpg"),
        ("remote.origin.uploadpack", "uploadpack"),
    ] {
        git(&styr.dir, &["config", key, &trap(name)]);
    }
    git(&styr.dir, &["config", "log.showSignature", "true"]);
    git(&styr.dir, &["config", "remote.origin.url", inner.to_str().unwrap()]);
    git(&styr.dir, &["config", "remote.origin.promisor", "true"]);
    git(&styr.dir.join("inner"), &["config", "core.fsmonitor", &trap("inner-fsmonitor")]);
    for hook in ["post-index-change", "pre-commit", "post-checkout", "reference-transaction"] {
        std::fs::copy(trap(hook), styr.dir.join(".git/hooks").join(hook)).unwrap();
    }
    put(&styr.dir, "a.txt", "one\n2\nthree\n");
    put(&styr.dir, "b.md", "new\n");
    put(&styr.dir, "inner/x", "changed inside\n");
    // An agent in the middle of a commit.
    put(&styr.dir, ".git/index.lock", "");
    std::fs::read_dir(&ran).unwrap().for_each(|f| std::fs::remove_file(f.unwrap().path()).unwrap());
    let before = everything(&styr.dir);
    let all = styr.changes(&t).await;
    let left: Vec<_> = std::fs::read_dir(&ran).unwrap().map(|f| f.unwrap().file_name()).collect();
    assert!(left.is_empty(), "these ran: {left:?}");
    assert_eq!(paths(&all), ["a.txt", "b.md"], "{all:#}");
    assert_eq!(file(&all, "a.txt")["filtered"], true, "what a filter would make of it is not known");
    assert!(file(&all, "a.txt")["patch"].is_null());
    assert_eq!(file(&all, "b.md")["patch"], "@@ -0,0 +1 @@\n+new\n");
    assert_eq!(everything(&styr.dir), before);
    let scratch = styr._home.path().join("changes");
    assert_eq!(std::fs::read_dir(scratch).unwrap().count(), 0, "Styr cleans up after itself");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_approved_folder_on_this_computer_is_read() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    let r = styr.http.get(format!("{}/api/threads/{t}/changes", styr.base)).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 401);
    let r = styr.http.get(format!("{}/api/threads/nobody/changes", styr.base)).bearer_auth(TOKEN).send().await.unwrap();
    assert_eq!(r.status().as_u16(), 400);

    // The same path now leads to a project nobody has approved.
    let other = styr.dir.with_file_name("other");
    std::fs::rename(&styr.dir, &other).unwrap();
    assert_eq!(styr.changes(&t).await["no"], "gone");
    std::os::unix::fs::symlink(&other, &styr.dir).unwrap();
    let all = styr.changes(&t).await;
    assert_eq!(all["no"], "untrusted");
    assert!(all["files"].is_null());

    let far = "ssh://nowhere.invalid/home/dev/project";
    styr.threads.trust(far).unwrap();
    let far = styr.threads.create(far, None, None, false, "far").await.unwrap().id;
    assert_eq!(styr.changes(&far).await["no"], "ssh");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_without_git_or_without_a_commit_or_inside_a_project() {
    let styr = Styr::start().await;
    let plain = styr.dir.with_file_name("plain");
    let fresh = styr.dir.with_file_name("fresh");
    let inside = styr.dir.join("part");
    for dir in [&plain, &fresh, &inside] {
        std::fs::create_dir(dir).unwrap();
        styr.threads.trust(dir.to_str().unwrap()).unwrap();
    }
    git(&fresh, &["init", "-q"]);
    let mut ids = vec![];
    for dir in [&plain, &fresh, &inside] {
        ids.push(styr.threads.create(dir.to_str().unwrap(), None, None, false, "x").await.unwrap().id);
        put(dir, "new.txt", "new\n");
    }
    put(&styr.dir, "a.txt", "outside the part\n");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(styr.changes(&ids[0]).await["no"], "no_git");
    let fresh = styr.changes(&ids[1]).await;
    assert!(fresh["commit"].is_null());
    assert_eq!(fresh["files"].as_array().unwrap().len() as u64 + fresh["before"].as_u64().unwrap_or(0), 1);
    let part = styr.changes(&ids[2]).await;
    assert_eq!(part["part"], true);
    assert!(!part.to_string().contains("a.txt"), "outside what the user approved: {part:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_is_too_much_is_left_out_and_told() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    put(&styr.dir, "huge.txt", "a line\n".repeat(400_000));
    put(&styr.dir, "long.txt", "a line that is not short\n".repeat(20_000));
    let all = styr.changes(&t).await;
    assert_eq!(file(&all, "huge.txt")["large"], true);
    assert!(file(&all, "huge.txt")["patch"].is_null());
    let long = file(&all, "long.txt");
    assert_eq!((&long["plus"], &long["cut"]), (&json!(20_000), &json!(true)));
    assert!(long["patch"].as_str().unwrap().len() <= 100_000 && long["patch"].as_str().unwrap().ends_with("short\n"));

    for n in 0..2100 {
        put(&styr.dir, &format!("many/{n:04}.txt"), "x\n");
    }
    let all = styr.changes(&t).await;
    assert_eq!(all["more_new"], true);
    assert_eq!(all["total"], 2000);
    assert_eq!(all["files"].as_array().unwrap().len(), 500);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn strange_names_stay_names() {
    use std::os::unix::ffi::OsStrExt;
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    let names = ["-rf", ":(top)x", "a\nb.txt", "\"q\"\tåä.txt", "*", " trailing "];
    for name in names {
        put(&styr.dir, name, "x\n");
    }
    std::fs::write(styr.dir.join(std::ffi::OsStr::from_bytes(b"\xff.txt")), "x\n").unwrap();
    let all = styr.changes(&t).await;
    assert_eq!(all["total"], 7);
    for name in names.into_iter().chain(["\u{fffd}.txt"]) {
        assert_eq!(file(&all, name)["patch"], "@@ -0,0 +1 @@\n+x\n", "{name:?}");
    }
}

/// Each of these is read from the repository's settings, which Git here does not load by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_kinds_of_repositories_and_a_conflict() {
    let home = TempDir::new().unwrap();
    let dir = home.path().join("project");
    std::fs::create_dir(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main", "--object-format=sha256"]);
    git(&dir, &["config", "core.autocrlf", "true"]);
    put(&dir, "a.txt", "one\n");
    put(&dir, "same.txt", "one\ntwo\n");
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "Start"]);
    let styr = Styr::serve(home, dir).await;
    let t = styr.in_folder().await;
    // Windows line ends, as Git itself would write them with this setting.
    put(&styr.dir, "same.txt", "one\r\ntwo\r\n");
    git(&styr.dir, &["switch", "-qc", "side"]);
    put(&styr.dir, "a.txt", "side\n");
    git(&styr.dir, &["commit", "-qm", "Side", "a.txt"]);
    git(&styr.dir, &["switch", "-q", "main"]);
    put(&styr.dir, "a.txt", "main\n");
    git(&styr.dir, &["commit", "-qm", "Main", "a.txt"]);
    let merge = std::process::Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.invalid", "merge", "-q", "side"])
        .current_dir(&styr.dir)
        .output()
        .unwrap();
    assert!(!merge.status.success(), "it must stop at the conflict");
    let all = styr.changes(&t).await;
    assert_eq!(paths(&all), ["a.txt"], "{all:#}");
    assert_eq!(file(&all, "a.txt")["kind"], "conflict");
    assert!(file(&all, "a.txt")["patch"].as_str().unwrap().contains("<<<<<<<"), "{all:#}");
}

/// Where a filter is named only decides who made it, not whether its files can be compared.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_filter_is_known_wherever_it_is_named() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    let mine = styr.dir.with_file_name("my attributes");
    std::fs::write(&mine, "b.txt filter=mine\n*.none filter=mine\n").unwrap();
    git(&styr.dir, &["config", "core.attributesFile", mine.to_str().unwrap()]);
    put(&styr.dir, ".git/info/attributes", "a.txt filter=strip\n");
    // What the project says goes before what the user says everywhere.
    put(&styr.dir, ".gitattributes", "*.none -filter\n");
    for name in ["a.txt", "b.txt", "c.txt", "d.none"] {
        put(&styr.dir, name, "changed\n");
    }
    let all = styr.changes(&t).await;
    for (name, filtered) in [("a.txt", true), ("b.txt", true), ("c.txt", false), ("d.none", false)] {
        let file = file(&all, name);
        assert_eq!((file["filtered"] == true, file["patch"].is_null()), (filtered, filtered), "{file:#}");
    }
    assert_eq!(all["minus"], 0, "lines nobody compared are not in the sum");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_in_two_parts_is_read() {
    let styr = Styr::start().await;
    git(&styr.dir, &["update-index", "--split-index"]);
    let t = styr.in_folder().await;
    put(&styr.dir, "a.txt", "one\n2\nthree\n");
    let all = styr.changes(&t).await;
    assert_eq!(paths(&all), ["a.txt"], "{all:#}");
}

/// Git sees such a change only by reading the file, since the index is not newer than it. A copy of the index must keep its time.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_in_the_same_moment_as_the_index_is_seen() {
    let styr = Styr::start().await;
    git(&styr.dir, &["config", "core.trustctime", "false"]);
    let set = |name: &str| {
        // Long ago, since Git may only look at whole seconds.
        let time = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(styr.dir.join(name)).unwrap().set_modified(time).unwrap();
    };
    set("a.txt");
    git(&styr.dir, &["update-index", "--refresh"]);
    let t = styr.in_folder().await;
    put(&styr.dir, "a.txt", "one\nTWO\nthree\n");
    set("a.txt");
    set(".git/index");
    assert_eq!(paths(&styr.changes(&t).await), ["a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_start_is_kept_through_a_restart_and_what_a_crash_left_is_not() {
    let mut styr = Styr::start().await;
    put(&styr.dir, "mine.txt", "mine\n");
    let t = styr.in_folder().await;
    let db = styr._home.path().join("styr.db");
    put(styr._home.path(), "changes/left/index", "from a crash");
    styr.threads = Threads::new(Store::open(&db).unwrap()).unwrap();
    styr.open().await;
    put(&styr.dir, "a.txt", "changed\n");
    let all = styr.changes(&t).await;
    assert_eq!((&all["since"], &all["before"]), (&json!("start"), &json!(1)));
    assert_eq!(paths(&all), ["a.txt"]);
    assert_eq!(std::fs::read_dir(styr._home.path().join("changes")).unwrap().count(), 0);
}

/// Never "no changes" when Styr does not know.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_repository_says_so_and_leaves_nothing_behind() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    let index = std::fs::read(styr.dir.join(".git/index")).unwrap();
    put(&styr.dir, ".git/index", "not an index");
    let all = styr.changes(&t).await;
    assert_eq!(all, json!({ "no": "failed" }));
    put(&styr.dir, ".git/index", index);
    assert_eq!(styr.changes(&t).await["total"], 0);
    std::fs::rename(styr.dir.join(".git/objects"), styr.dir.join(".git/lost")).unwrap();
    assert!(styr.changes(&t).await["no"].is_string());
    assert_eq!(std::fs::read_dir(styr._home.path().join("changes")).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn files_changed_again_are_counted_among_all_and_not_only_the_listed() {
    let styr = Styr::start().await;
    put(&styr.dir, "z.txt", "mine\n");
    let t = styr.in_folder().await;
    assert!(styr.changes(&t).await["mixed"].is_null());
    put(&styr.dir, "z.txt", "mine\nand the agent's\n");
    for n in 0..500 {
        put(&styr.dir, &format!("many/{n:03}.txt"), "x\n");
    }
    let all = styr.changes(&t).await;
    assert!(!paths(&all).contains(&"z.txt"));
    assert_eq!((&all["total"], &all["mixed"], &all["plus"]), (&json!(501), &json!(1), &json!(500)));
}

// From an independent review. Each of these fails on 70f4e47.

/// A copy is checked out in the same second as its index, so Git compares the content of its files once more. Without the
/// filter none of them is what the index says.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_files_with_a_filter_are_not_changed_only_because_the_copy_is_new() {
    let styr = Styr::start().await;
    git(&styr.dir, &["config", "filter.up.clean", "tr a-z A-Z"]);
    git(&styr.dir, &["config", "filter.up.smudge", "tr A-Z a-z"]);
    put(&styr.dir, ".gitattributes", "*.dat filter=up\n");
    for n in 0..20 {
        put(&styr.dir, &format!("{n}.dat"), "content\n");
    }
    git(&styr.dir, &["add", "-A"]);
    git(&styr.dir, &["commit", "-qm", "Filtered"]);
    let t = styr.begin("hej", true).await;
    let all = styr.changes(&t).await;
    // Asked last, since it writes the index.
    let copy = PathBuf::from(styr.threads.list().await[0].cwd.clone());
    assert_eq!(git(&copy, &["status", "--porcelain"]), "", "nothing has touched the copy");
    assert_eq!(all["total"], 0, "{all:#}");
}

/// The same path, approved, with a clone of the project the thread began in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_another_project_at_the_same_path_is_not_what_the_thread_changed() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    let clone = styr.dir.with_file_name("clone");
    git(styr.dir.parent().unwrap(), &["clone", "-q", styr.dir.to_str().unwrap(), clone.to_str().unwrap()]);
    put(&clone, "theirs.txt", "never touched by this thread\n");
    // Windows does not move a folder while the resting agent is in it.
    styr.threads.stop_idle(-1).await;
    let moved = styr.dir.with_file_name("moved");
    for _ in 0..200 {
        if std::fs::rename(&styr.dir, &moved).is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(moved.exists(), "the folder is still in use");
    std::fs::rename(&clone, &styr.dir).unwrap();
    let all = styr.changes(&t).await;
    assert!(!all.to_string().contains("theirs.txt"), "{all:#}");
}

/// Written by the user before the thread. The agent only merged it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_commits_older_than_the_thread_are_not_counted_as_its_lines() {
    let styr = Styr::start().await;
    git(&styr.dir, &["switch", "-qc", "mine"]);
    put(&styr.dir, "mine.txt", "my own work\n".repeat(30));
    git(&styr.dir, &["add", "-A"]);
    git(&styr.dir, &["commit", "-qm", "My earlier work"]);
    git(&styr.dir, &["switch", "-q", "main"]);
    let t = styr.in_folder().await;
    git(&styr.dir, &["merge", "-q", "mine"]);
    let all = styr.changes(&t).await;
    assert!(all["plus"] == 0 || all["moved"] == true, "claimed without a word: {all:#}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_the_users_new_file_is_not_the_agents_lines_when_it_is_moved() {
    let styr = Styr::start().await;
    put(&styr.dir, "notes.txt", "my\nown\nnotes\n");
    let t = styr.in_folder().await;
    std::fs::rename(styr.dir.join("notes.txt"), styr.dir.join("moved.txt")).unwrap();
    let all = styr.changes(&t).await;
    assert_eq!(all["plus"], 0, "{all:#}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_a_file_from_before_that_can_now_be_run_is_told() {
    use std::os::unix::fs::PermissionsExt;
    let styr = Styr::start().await;
    put(&styr.dir, "a.txt", "mine\n");
    let t = styr.in_folder().await;
    std::fs::set_permissions(styr.dir.join("a.txt"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let all = styr.changes(&t).await;
    assert_eq!(paths(&all), ["a.txt"], "{all:#}");
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_an_untouched_file_from_before_with_a_name_that_is_not_utf8_is_left_out() {
    use std::os::unix::ffi::OsStrExt;
    let styr = Styr::start().await;
    std::fs::write(styr.dir.join(std::ffi::OsStr::from_bytes(b"mine\xff.txt")), "mine\n").unwrap();
    let t = styr.in_folder().await;
    let all = styr.changes(&t).await;
    assert_eq!((&all["total"], &all["before"]), (&json!(0), &json!(1)), "{all:#}");
}

/// A file far above the 2 MB limit must not be read to its end. It has no content on the disk, so this costs no space.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_one_huge_file_does_not_hide_everything_else() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    put(&styr.dir, "a.txt", "changed\n");
    std::fs::File::create(styr.dir.join("huge.img")).unwrap().set_len(200 << 30).unwrap();
    let all = styr.changes(&t).await;
    assert!(all["no"].is_null(), "{all:#}");
    assert_eq!(file(&all, "huge.img")["large"], true);
}

/// A pipe with the name of the index's other part. Opening it waits for a writer that never comes.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn review_reading_the_index_ends_with_the_time_for_the_look() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    let index = std::fs::read(styr.dir.join(".git/index")).unwrap();
    let sum: String = index[index.len() - 20..].iter().map(|b| format!("{b:02x}")).collect();
    let pipe = styr.dir.join(".git").join(format!("sharedindex.{sum}"));
    assert!(std::process::Command::new("mkfifo").arg(&pipe).status().unwrap().success());
    let said = tokio::time::timeout(Duration::from_secs(18), styr.changes(&t)).await;
    // Lets the reader go, or this test would never end either.
    drop(std::fs::File::options().read(true).write(true).open(&pipe).unwrap());
    assert!(said.is_ok(), "a look has 15 seconds");
}

// The other faults from the same review.

/// What was made before the thread and then moved onto its branch.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn older_work_brought_into_a_separate_copy_is_told() {
    let styr = Styr::start().await;
    git(&styr.dir, &["switch", "-qc", "mine"]);
    put(&styr.dir, "mine.txt", "my own work\n");
    git(&styr.dir, &["add", "-A"]);
    git(&styr.dir, &["commit", "-qm", "My earlier work"]);
    git(&styr.dir, &["switch", "-q", "main"]);
    let t = styr.begin("hej", true).await;
    let copy = PathBuf::from(styr.threads.list().await[0].cwd.clone());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    put(&copy, "agent.txt", "work\n");
    git(&copy, &["add", "-A"]);
    git(&copy, &["commit", "-qm", "The agent's"]);
    assert!(styr.changes(&t).await["moved"].is_null(), "only its own");
    git(&copy, &["rebase", "-q", "mine"]);
    let all = styr.changes(&t).await;
    assert_eq!((&all["since"], &all["moved"]), (&json!("branch"), &json!(true)), "{all:#}");
}

/// The answer must not depend on whether there is something new too, which makes Git write the index again.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_file_with_a_filter_is_told_and_its_neighbours_are_not() {
    let styr = Styr::start().await;
    git(&styr.dir, &["config", "filter.up.clean", "tr a-z A-Z"]);
    git(&styr.dir, &["config", "filter.up.smudge", "tr A-Z a-z"]);
    put(&styr.dir, ".gitattributes", "*.dat filter=up\n");
    for name in ["a.dat", "b.dat", "c.dat"] {
        put(&styr.dir, name, "content\n");
    }
    git(&styr.dir, &["add", "-A"]);
    git(&styr.dir, &["commit", "-qm", "Filtered"]);
    let t = styr.in_folder().await;
    assert!(styr.changes(&t).await["before"] == 0, "nor are they the user's changes");
    put(&styr.dir, "a.dat", "longer content\n");
    put(&styr.dir, "new.dat", "new\n");
    put(&styr.dir, "b.txt", "changed\n");
    let all = styr.changes(&t).await;
    assert_eq!(paths(&all), ["a.dat", "b.txt", "new.dat"], "{all:#}");
    assert_eq!((&all["plus"], &file(&all, "a.dat")["filtered"]), (&json!(1), &json!(true)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_inside_that_had_moved_already_is_never_said_to_be_the_same() {
    let styr = Styr::start().await;
    let inner = styr.dir.with_file_name("inner");
    std::fs::create_dir(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    git(&inner, &["commit", "-q", "--allow-empty", "-m", "One"]);
    git(&styr.dir, &["submodule", "--quiet", "add", inner.to_str().unwrap(), "inner"]);
    git(&styr.dir, &["commit", "-qm", "Inner"]);
    let inner = styr.dir.join("inner");
    git(&inner, &["commit", "-q", "--allow-empty", "-m", "Two"]);
    let t = styr.in_folder().await;
    git(&inner, &["commit", "-q", "--allow-empty", "-m", "Three"]);
    let all = styr.changes(&t).await;
    assert_eq!((&file(&all, "inner")["mixed"], &all["before"], &all["plus"]), (&json!(true), &json!(0), &json!(0)), "{all:#}");
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn names_that_look_the_same_do_not_share_their_lines() {
    use std::os::unix::ffi::OsStrExt;
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    for (name, text) in [(b"\xfe.txt", "first\n"), (b"\xff.txt", "second\n")] {
        std::fs::write(styr.dir.join(std::ffi::OsStr::from_bytes(name)), text).unwrap();
    }
    let all = styr.changes(&t).await;
    let patches: Vec<_> = all["files"].as_array().unwrap().iter().map(|f| f["patch"].clone()).collect();
    assert_eq!(patches, ["@@ -0,0 +1 @@\n+first\n", "@@ -0,0 +1 @@\n+second\n"]);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_index_too_large_to_copy_is_told() {
    let styr = Styr::start().await;
    let t = styr.in_folder().await;
    std::fs::File::options().write(true).open(styr.dir.join(".git/index")).unwrap().set_len(1 << 40).unwrap();
    assert_eq!(styr.changes(&t).await, json!({ "no": "large" }));
}

#[tokio::test]
async fn the_copy_of_another_thread_is_not_what_this_thread_changed() {
    let t = Styr::start().await;
    // Many projects do not ignore the folder with copies.
    put(&t.dir, ".gitignore", "");
    git(&t.dir, &["commit", "-qam", "nothing ignored"]);
    let id = t.begin("hej", false).await;
    t.done(&id).await;
    let other = t.begin("hej", true).await;
    t.done(&other).await;
    let all = t.changes(&id).await;
    assert_eq!(all["total"], 0, "{all}");
}
