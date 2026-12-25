use super::*;

struct Place {
    _dir: tempfile::TempDir,
    root: PathBuf,
    copy: Copy,
}

const THREAD: &str = "0190-thread";

fn git(at: &Path, args: &[&str]) {
    let mut git = Command::new("git");
    git.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "gc.auto=0", "-c", "maintenance.auto=false"]).args(args);
    let out = git.current_dir(at).output().expect("git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn put(root: &Path, name: &str, content: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
    fs::write(path, content).expect("a file");
}

/// A project with one commit and a copy of it for the thread.
fn place(files: &[(&str, &str)]) -> Place {
    place_in("project", files)
}

fn place_in(project: &str, files: &[(&str, &str)]) -> Place {
    let dir = tempfile::tempdir().expect("a folder");
    let project = dir.path().join(project);
    fs::create_dir_all(&project).expect("a folder");
    git(&project, &["init", "--quiet"]);
    for (name, content) in files {
        put(&project, name, content);
    }
    git(&project, &["-c", "core.autocrlf=false", "add", "-A", "-f"]);
    git(&project, &["commit", "--quiet", "--allow-empty", "-m", "one"]);
    let name = copy::name(THREAD);
    let root = project.join(".claude").join("worktrees").join(&name);
    git(&project, &["worktree", "add", "--quiet", "-b", &name, root.to_str().expect("a path")]);
    let copy = Copy::of(THREAD, &root).expect("the copy");
    assert!(copy.whole());
    Place { _dir: dir, root, copy }
}

impl Place {
    fn take(&self) -> String {
        self.copy.commit(self.copy.take(&Point::default()).expect("a snapshot")).expect("a point")
    }

    fn back(&self, id: &str) -> Result<String> {
        let look = self.copy.look(id)?;
        let (before, changes) = self.copy.back(id, &look.seen, 1)?;
        assert_eq!(changes, look.files.len());
        self.copy.finish(&before, 1)?;
        Ok(before)
    }

    fn changes(&self, id: &str) -> Vec<(&'static str, String)> {
        self.copy.look(id).expect("a look").files.into_iter().map(|f| (f.what, f.path)).collect()
    }

    fn all(&self) -> BTreeMap<String, String> {
        all(&self.root)
    }
}

/// Everything in a folder with its content, permissions and links, but not Git's own.
fn all(root: &Path) -> BTreeMap<String, String> {
    fn walk(root: &Path, at: &Path, found: &mut BTreeMap<String, String>) {
        for entry in fs::read_dir(at).expect("a folder") {
            let path = entry.expect("an entry").path();
            let name = String::from_utf8_lossy(&bytes(path.strip_prefix(root).expect("inside").into())).replace('\\', "/");
            let about = fs::symlink_metadata(&path).expect("there");
            if name == ".git" {
                continue;
            }
            if about.is_symlink() {
                found.insert(name, format!("link {:?}", fs::read_link(&path).expect("a link")));
            } else if about.is_dir() {
                walk(root, &path, found);
            } else {
                found.insert(name, format!("{:o} {:?}", mode(&about), fs::read(&path).expect("a file")));
            }
        }
    }
    let mut found = BTreeMap::new();
    walk(root, root, &mut found);
    found
}

#[test]
fn every_byte_comes_back_whatever_the_project_asks_git_to_do() {
    let marker = tempfile::tempdir().expect("a folder");
    let ran = marker.path().join("ran");
    let place = place(&[(".gitattributes", "* text=auto eol=crlf\n*.bin filter=evil\n*.id ident\n"), ("a.txt", "one\n"), ("x.bin", "raw")]);
    let evil = format!("touch '{}'; tr a-z A-Z", ran.display().to_string().replace('\\', "/"));
    let project = place.root.ancestors().nth(3).expect("the project").to_path_buf();
    for (name, value) in [
        ("filter.evil.clean", &evil),
        ("filter.evil.smudge", &evil),
        ("filter.evil.required", &"true".into()),
        ("core.fsmonitor", &evil),
        ("core.hooksPath", &marker.path().display().to_string()),
    ] {
        git(&project, &["config", name, value]);
    }
    for hook in ["post-index-change", "reference-transaction", "post-checkout", "fsmonitor-watchman"] {
        put(marker.path(), hook, format!("#!/bin/sh\ntouch '{}'\n", ran.display().to_string().replace('\\', "/")));
        set_mode(&marker.path().join(hook), 0o755).expect("a hook");
    }
    put(&place.root, "a.txt", "mixed\r\nlines\nand \r alone");
    put(&place.root, "x.bin", b"\0\x01\xff\r\n");
    put(&place.root, "y.id", "$Id$ $Id: something $");
    let first = place.all();
    let id = place.take();
    for name in ["a.txt", "x.bin", "y.id"] {
        put(&place.root, name, "other\n");
    }
    let second = place.all();
    let before = place.back(&id).expect("back");
    assert_eq!(place.all(), first);
    place.back(&before).expect("forward");
    assert_eq!(place.all(), second);
    assert!(!ran.exists(), "a program from the project ran");
}

#[test]
fn ignored_files_are_never_touched_whenever_they_were_ignored() {
    let place = place(&[(".gitignore", "*.log\nbuild/\n"), ("kept.log", "tracked all the same"), ("a.txt", "a")]);
    for (name, text) in [("b.log", "ignored"), ("build/deep/out", "ignored"), ("some/only.log", "ignored"), ("mine.txt", "untracked")] {
        put(&place.root, name, text);
    }
    let id = place.take();
    put(&place.root, "kept.log", "changed");
    put(&place.root, "b.log", "changed too");
    put(&place.root, "some/new.txt", "beside an ignored one");
    // Now other files are ignored than then.
    put(&place.root, ".gitignore", "mine.txt\n*.new\n");
    put(&place.root, "mine.txt", "changed while ignored");
    put(&place.root, "c.new", "new and ignored");
    let second = place.all();
    let look = place.copy.look(&id).expect("a look");
    let kept: Vec<_> = look.kept.iter().map(|k| k.path.as_str()).collect();
    assert_eq!(kept, ["b.log", "build/deep/out", "some/only.log"], "ignored then, so not known: {look:?}");
    let want = [("change", ".gitignore"), ("change", "kept.log"), ("change", "mine.txt"), ("remove", "some/new.txt")];
    assert_eq!(place.changes(&id), want.map(|(a, b)| (a, b.to_string())));
    let before = place.back(&id).expect("back");
    let now = place.all();
    assert!(
        now["mine.txt"].ends_with(&format!("{:?}", b"untracked")) && now["kept.log"].ends_with(&format!("{:?}", b"tracked all the same"))
    );
    for name in ["b.log", "build/deep/out", "some/only.log", "c.new"] {
        assert_eq!(now[name], second[name], "{name}");
    }
    place.back(&before).expect("forward");
    assert_eq!(place.all(), second);
}

#[test]
fn other_git_projects_and_large_files_are_left_and_told() {
    let place = place(&[("a.txt", "a")]);
    let inner = place.root.join("inner");
    fs::create_dir(&inner).expect("a folder");
    git(&inner, &["init", "--quiet"]);
    put(&inner, "work.txt", "not saved anywhere");
    let id = place.take();
    put(&place.root, "a.txt", "b");
    put(&inner, "work.txt", "newer");
    // Takes no room, but counts as large.
    File::create(place.root.join("huge")).and_then(|f| f.set_len(LARGE + 1)).expect("a large file");
    let look = place.copy.look(&id).expect("a look");
    assert_eq!(look.kept.iter().map(|k| k.path.as_str()).collect::<Vec<_>>(), ["huge", "inner"], "{look:?}");
    place.back(&id).expect("back");
    assert_eq!(fs::read(inner.join("work.txt")).expect("there"), b"newer");
    assert_eq!(fs::metadata(place.root.join("huge")).expect("there").len(), LARGE + 1);
    assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), b"a");
}

#[test]
fn what_is_in_the_way_and_not_known_stops_all_of_it() {
    let place = place(&[(".gitignore", "*.log\n"), ("a.txt", "a"), ("thing", "a file")]);
    let id = place.take();
    fs::remove_file(place.root.join("thing")).expect("gone");
    put(&place.root, "thing/secret.log", "ignored, in a folder where the file was");
    put(&place.root, "a.txt", "b");
    let before = place.all();
    let why = place.copy.look(&id).expect_err("in the way").to_string();
    assert!(why.contains("thing/secret.log is in the way"), "{why}");
    assert_eq!(place.all(), before);
}

#[test]
fn a_damaged_or_forged_point_changes_nothing() {
    let place = place(&[("a.txt", "a")]);
    let id = place.take();
    let point = place.copy.store.join("points").join(&id);
    let whole = fs::read(&point).expect("a point");
    let outside = place._dir.path().join("outside");
    fs::write(&outside, "safe").expect("a file");
    put(&place.root, "a.txt", "b");
    let before = place.all();
    let line = whole.iter().position(|b| *b == b'\n').expect("a line") + 1;
    let blob = "a".repeat(40);
    for bad in ["../../../../outside", "/etc/passwd", "a/../../b", ".git/config", "sub/.GIT/hooks/x", "a//b", ""] {
        let forged = [&whole[..line], format!("f 420 {blob}\t{bad}\0end\t\0").as_bytes()].concat();
        fs::write(&point, forged).expect("a point");
        assert!(place.copy.look(&id).is_err(), "{bad}");
    }
    for end in (line..whole.len() - 1).step_by(3) {
        fs::write(&point, &whole[..end]).expect("a point");
        assert!(place.copy.look(&id).is_err(), "cut at {end}");
    }
    // The list is fine, but the content has gone.
    fs::write(&point, String::from_utf8(whole).expect("text").replacen("a.txt", "b.txt", 1)).expect("a point");
    fs::write(&point, [format!("{{\"at\":0,\"back\":false}}\nf 420 {blob}\ta.txt\0end\t\0")].concat()).expect("a point");
    let look = place.copy.look(&id).expect("a look");
    let why = place.copy.back(&id, &look.seen, 1).expect_err("no content").to_string();
    assert!(why.starts_with("Nothing was put back."), "{why}");
    assert_eq!(place.all(), before);
    assert_eq!(fs::read(outside).expect("there"), b"safe");
    assert!(place.copy.points().expect("points").iter().all(|p| !p.back), "and nothing says that it was cut off");
}

#[test]
fn only_the_newest_points_are_kept_with_all_they_need() {
    let place = place(&[("a.txt", "0")]);
    let mut ids = vec![];
    for n in 1..=MANY {
        put(&place.root, "a.txt", format!("version {n}"));
        ids.push(place.take());
    }
    // A snapshot on its way holds the cleaning up, since nothing else knows what it needs.
    let waiting = place.copy.take(&Point::default()).expect("a snapshot");
    place.copy.tidy().expect("nothing");
    assert_eq!(place.copy.points().expect("points").len(), MANY);
    drop(waiting);
    place.copy.tidy().expect("tidy");
    assert_eq!(place.copy.points().expect("points").len(), KEPT);
    assert!(place.copy.look(&ids[0]).expect_err("gone").to_string().contains("no longer there"));
    let objects =
        fs::read_dir(place.copy.store.join("objects")).expect("objects").flatten().flat_map(|d| fs::read_dir(d.path())).flatten().count();
    assert!(objects <= KEPT + 1, "{objects} objects");
    for (n, id) in ids.iter().enumerate().skip(MANY - KEPT).filter(|(n, _)| n + 1 < MANY) {
        place.back(id).expect("back");
        assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), format!("version {}", n + 1).as_bytes());
    }
}

#[test]
fn another_threads_copy_or_a_folder_that_only_looks_like_one_is_not_ours() {
    let place = place(&[("a.txt", "a")]);
    let project = place.root.ancestors().nth(3).expect("the project");
    assert!(Copy::of("another-1234", &place.root).is_none());
    assert!(Copy::of(THREAD, project).is_none());
    fs::remove_file(place.root.join(".git")).expect("gone");
    assert!(Copy::of(THREAD, &place.root).is_none());
    git(&place.root, &["init", "--quiet"]);
    assert!(Copy::of(THREAD, &place.root).is_none(), "a project of its own at the same path");
}

#[test]
fn strange_and_long_names() {
    // The name of the project is part of a list of paths that Git reads.
    let place = place_in(if cfg!(windows) { "a;b 'c' å" } else { "a:b;\"c\" \\ å" }, &[("a.txt", "a")]);
    let long = format!("{}/{}/{}.txt", "long".repeat(30), "er".repeat(40), "name".repeat(20));
    let mut names = vec!["-n", "with space", "åäö", "#x", "!y", "'q'", long.as_str(), "a.txt/../b.txt"];
    if cfg!(unix) {
        names.extend(["new\nline", "\"quoted\"", "back\\slash", "end\r", "tab\tin", "*?["]);
    }
    for name in &names {
        let path = name
            .split('/')
            .fold(place.copy.root.clone(), |p, part| if part == ".." { p.parent().expect("a folder").into() } else { p.join(part) });
        fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
        fs::write(path, format!("in {name}")).expect("a file");
    }
    // Other systems only take names that are text.
    #[cfg(target_os = "linux")]
    fs::write(place.root.join(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff\xfe")), "no words").expect("a file");
    let first = all(&place.copy.root);
    let id = place.take();
    for entry in fs::read_dir(&place.copy.root).expect("a folder").flatten().filter(|e| e.file_name() != ".git") {
        if entry.path().is_dir() { fs::remove_dir_all(entry.path()) } else { fs::remove_file(entry.path()) }.expect("gone");
    }
    let before = place.back(&id).expect("back");
    assert_eq!(all(&place.copy.root), first);
    place.back(&before).expect("forward");
    assert!(place.all().is_empty());
}

/// Only means something where the disk takes both ways to write a name for the same file, as Windows and macOS mostly do.
#[test]
fn a_new_way_to_write_a_name_is_undone_without_losing_the_file() {
    let place = place(&[("Readme.md", "one"), ("Src/Deep.txt", "deep")]);
    let id = place.take();
    git(&place.root, &["mv", "Readme.md", "other"]);
    git(&place.root, &["mv", "other", "README.md"]);
    git(&place.root, &["mv", "Src", "aside"]);
    git(&place.root, &["mv", "aside", "src"]);
    let renamed = place.all();
    let before = place.back(&id).expect("back");
    assert_eq!(place.all().into_keys().collect::<Vec<_>>(), ["Readme.md", "Src/Deep.txt"]);
    put(&place.root, "Readme.md", "two");
    place.back(&before).expect("forward");
    assert_eq!(place.all(), renamed);
}

/// Git leaves such a folder out of its list of what it ignores.
#[test]
fn what_is_in_an_ignored_folder_where_a_tracked_file_was_stays() {
    let place = place(&[(".gitignore", "made\n"), ("a.txt", "a")]);
    put(&place.root, "made", "a file");
    git(&place.root, &["add", "-A", "-f"]);
    fs::remove_file(place.root.join("made")).expect("gone");
    put(&place.root, "made/keys", "only here");
    let id = place.take();
    put(&place.root, ".gitignore", "");
    put(&place.root, "a.txt", "b");
    let look = place.copy.look(&id).expect("a look");
    assert!(look.kept.iter().any(|k| k.path == "made/keys"), "{look:?}");
    place.back(&id).expect("back");
    assert_eq!(fs::read(place.root.join("made/keys")).expect("still there"), b"only here");
    assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), b"a");
}

#[test]
fn what_was_in_a_project_inside_stays_when_it_is_no_project_any_more() {
    let place = place(&[("a.txt", "a")]);
    put(&place.root, "inner/work", "only here");
    git(&place.root.join("inner"), &["init", "--quiet"]);
    git(&place.root.join("inner"), &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "--quiet", "--allow-empty", "-m", "x"]);
    let id = place.take();
    fs::remove_dir_all(place.root.join("inner/.git")).expect("gone");
    put(&place.root, "a.txt", "b");
    place.back(&id).expect("back");
    assert_eq!(fs::read(place.root.join("inner/work")).expect("still there"), b"only here");
    assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), b"a");
}

/// How long a message has to wait. Run alone: `cargo test --release -p styrd --lib measure_snapshots -- --ignored --nocapture`.
#[test]
#[ignore = "only measures"]
fn measure_snapshots() {
    for count in [100, 2_000, 20_000] {
        let files: Vec<(String, String)> =
            (0..count).map(|n| (format!("src/{}/{}/file{n}.ts", n % 40, n % 7), format!("line of {n}\n").repeat(300))).collect();
        let place = place(&files.iter().map(|(n, t)| (n.as_str(), t.as_str())).collect::<Vec<_>>());
        let time = |what: &str, prepare: &dyn Fn(usize), work: &dyn Fn()| {
            let mut took: Vec<f64> = (0..9)
                .map(|n| {
                    prepare(n);
                    let began = std::time::Instant::now();
                    work();
                    began.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            took.sort_by(f64::total_cmp);
            println!("{count} files, {what}: median {:.0} ms, slowest {:.0} ms", took[4], took[8]);
        };
        let forget = |_| drop(fs::remove_file(place.copy.store.join("seen")));
        time("the first message", &forget, &|| drop(place.take()));
        std::thread::sleep(std::time::Duration::from_millis(200));
        place.take();
        let ten = |n| (0..10).for_each(|m| put(&place.root, &format!("src/{m}/{m}/file{m}.ts"), format!("{n}")));
        time("a later one, ten files changed", &ten, &|| drop(place.take()));
        let id = place.take();
        time("a look", &ten, &|| drop(place.copy.look(&id)));
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn a_link_is_put_back_and_never_followed() {
        let place = place(&[("dir/a.txt", "a"), ("b.txt", "b")]);
        let outside = place._dir.path().join("outside");
        put(&outside, "a.txt", "theirs");
        put(&outside, "c.txt", "theirs");
        symlink("/nowhere/at/all", place.root.join("broken")).expect("a link");
        symlink(outside.join("c.txt"), place.root.join("out")).expect("a link");
        let first = place.all();
        let id = place.take();
        // A folder becomes a link out of the copy, a link a file, and a file a link.
        fs::remove_dir_all(place.root.join("dir")).expect("gone");
        symlink(&outside, place.root.join("dir")).expect("a link");
        fs::remove_file(place.root.join("out")).expect("gone");
        put(&place.root, "out", "a file now");
        fs::remove_file(place.root.join("b.txt")).expect("gone");
        symlink(outside.join("c.txt"), place.root.join("b.txt")).expect("a link");
        let second = place.all();
        let before = place.back(&id).expect("back");
        assert_eq!(place.all(), first);
        place.back(&before).expect("forward");
        assert_eq!(place.all(), second);
        assert_eq!(all(&outside).len(), 2);
        assert!(all(&outside).values().all(|v| v.ends_with(&format!("{:?}", b"theirs"))));
    }

    #[test]
    fn another_name_for_a_file_outside_keeps_its_content() {
        let place = place(&[("a.txt", "a")]);
        let id = place.take();
        let outside = place._dir.path().join("outside");
        fs::write(&outside, "theirs").expect("a file");
        fs::remove_file(place.root.join("a.txt")).expect("gone");
        fs::hard_link(&outside, place.root.join("a.txt")).expect("another name");
        place.back(&id).expect("back");
        assert_eq!(fs::read(outside).expect("there"), b"theirs");
        assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), b"a");
    }

    /// Git warns and goes on. What it did not see must not look new once it can be read.
    #[test]
    fn a_folder_that_cannot_be_read_gives_no_undo_point() {
        let place = place(&[("a.txt", "a")]);
        put(&place.root, "closed/theirs", "kept");
        set_mode(&place.root.join("closed"), 0).expect("closed");
        // An administrator can read anything, so this proves nothing for one.
        let closed = fs::read_dir(place.root.join("closed")).is_err();
        let taken = place.copy.take(&Point::default()).map(|_| ());
        set_mode(&place.root.join("closed"), 0o755).expect("open");
        assert_eq!(taken.is_err(), closed, "{taken:?}");
    }

    #[test]
    fn if_one_file_is_stuck_all_are_moved_back() {
        let place = place(&[("a.txt", "a"), ("dir/b.txt", "b"), ("z.txt", "z")]);
        let id = place.take();
        for name in ["a.txt", "dir/b.txt", "z.txt", "new/c.txt"] {
            put(&place.root, name, "work");
        }
        let before = place.all();
        set_mode(&place.root.join("dir"), 0o555).expect("a locked folder");
        // The administrator may move anything, so this proves nothing for one.
        let locked = fs::write(place.root.join("dir/try"), "").is_err();
        if locked {
            let look = place.copy.look(&id).expect("a look");
            let why = place.copy.back(&id, &look.seen, 1).expect_err("stuck").to_string();
            assert!(why.starts_with("Nothing was put back.") && why.contains("dir/b.txt"), "{why}");
            assert_eq!(place.all(), before);
            assert!(place.copy.points().expect("points").iter().all(|p| !p.back));
        }
        set_mode(&place.root.join("dir"), 0o755).expect("unlocked");
        fs::remove_file(place.root.join("dir/try")).ok();
        place.back(&id).expect("back");
        assert_eq!(fs::read(place.root.join("dir/b.txt")).expect("there"), b"b");
    }

    /// Run with TMPDIR on a small disk of its own, such as a tmpfs of 24 MB: `cargo test -p styrd --lib full_disk -- --ignored`.
    #[test]
    #[ignore = "needs a small disk of its own"]
    fn a_full_disk_changes_nothing() {
        let place = place(&[("a.txt", "a")]);
        // Content that cannot be made smaller, so what is stored takes as much room.
        let mut dice = Dice(7);
        let mut noise = |size: usize| (0..size).map(|_| dice.throw(256) as u8).collect::<Vec<_>>();
        for name in ["one", "two", "dir/three"] {
            put(&place.root, name, noise(700_000));
        }
        let id = place.take();
        for name in ["one", "two", "dir/three", "four"] {
            put(&place.root, name, noise(600_000));
        }
        let was = place.all();
        let filler = place._dir.path().join("filler");
        let (mut stopped, mut done) = (0, 0);
        for room in (0..80u64).map(|n| n * 65_536) {
            let mut fill = File::create(&filler).expect("a file");
            while fill.write_all(&[0; 65_536]).is_ok() {}
            fill.set_len(fill.metadata().expect("there").len().saturating_sub(room)).expect("some room");
            let taken = place.copy.take(&Point::default()).map(|_| ());
            let look = place.copy.look(&id);
            let went = look.and_then(|look| place.copy.back(&id, &look.seen, 1));
            match went {
                Err(why) => {
                    stopped += 1;
                    fs::remove_file(&filler).expect("gone");
                    assert_eq!(place.all(), was, "with {room} bytes: {why:#}");
                }
                Ok((before, _)) => {
                    done += 1;
                    fs::remove_file(&filler).expect("gone");
                    place.copy.finish(&before, 1).expect("finished");
                    place.back(&before).expect("forward");
                    assert_eq!(place.all(), was, "with {room} bytes");
                }
            }
            assert!(place.copy.points().expect("points").iter().all(|p| !p.back || p.done), "with {room} bytes, {taken:?}");
        }
        eprintln!("{stopped} stopped with nothing changed, {done} done");
        assert!(stopped > 5 && done > 5);
    }

    /// Any edits at all, there and back again. Every file is compared, also the ignored ones that must not change.
    #[test]
    fn random_edits_there_and_back() {
        let seeds = std::env::var("UNDO_SEEDS").ok().and_then(|n| n.parse().ok()).unwrap_or(25u64);
        let from = std::env::var("UNDO_FROM").ok().and_then(|n| n.parse().ok()).unwrap_or(1u64);
        for seed in from..from + seeds {
            random(seed);
        }
    }

    struct Dice(u64);
    impl Dice {
        fn throw(&mut self, sides: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) % sides
        }
    }

    fn name(dice: &mut Dice) -> String {
        const PARTS: [&str; 9] = ["a", "b", "c", "x.log", "d e", "A", "å", "build", "-f"];
        (0..=dice.throw(3)).map(|_| PARTS[dice.throw(9) as usize]).collect::<Vec<_>>().join("/")
    }

    fn edit(root: &Path, outside: &Path, dice: &mut Dice) {
        let path = root.join(name(dice));
        // Like a program that works there: whatever is in the way goes.
        let clear = |path: &Path| {
            // The outermost first, so nothing is reached through a link.
            for at in path.ancestors().take_while(|at| *at != root).collect::<Vec<_>>().into_iter().rev() {
                match fs::symlink_metadata(at) {
                    Ok(about) if about.is_dir() && at == path => fs::remove_dir_all(at).expect("gone"),
                    Ok(about) if !about.is_dir() => fs::remove_file(at).expect("gone"),
                    _ => {}
                }
            }
        };
        match dice.throw(12) {
            0..=5 => {
                clear(&path);
                fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
                let content: Vec<u8> = (0..dice.throw(300)).map(|_| dice.throw(256) as u8).collect();
                fs::write(&path, content).expect("a file");
            }
            6 | 7 => clear(&path),
            8 => {
                clear(&path);
                fs::create_dir_all(path.parent().expect("a folder")).expect("a folder");
                symlink(if dice.throw(2) == 0 { outside } else { Path::new("a") }, &path).expect("a link");
            }
            // Not through a link.
            9 if path.canonicalize().is_ok_and(|real| real == path) && path.is_file() => {
                set_mode(&path, [0o644, 0o755, 0o600, 0o444][dice.throw(4) as usize]).expect("permissions");
            }
            10 => put(root, ".gitignore", ["*.log\nbuild/\n", "*.log\n", "a/b\n", ""][dice.throw(4) as usize]),
            11 => {
                let args: &[&str] =
                    [&["add", "-A"][..], &["commit", "--quiet", "--allow-empty", "-m", "x"], &["reset", "--quiet"]][dice.throw(3) as usize];
                git(root, args);
            }
            _ => {}
        }
    }

    fn random(seed: u64) {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let place = place(&[(".gitignore", "*.log\nbuild/\n"), ("a/b", "1"), ("b", "2"), ("c/d e/a", "3")]);
        let outside = place._dir.path().join("outside");
        put(&outside, "a", "theirs");
        put(&outside, "b/c", "theirs");
        let theirs = all(&outside);
        let ignored = || {
            let git = |args: &[&str]| {
                let out = Command::new("git").args(args).current_dir(&place.root).output().expect("git");
                out.stdout.split(|b| *b == 0).map(|n| String::from_utf8_lossy(n).into_owned()).collect::<HashSet<_>>()
            };
            git(&["ls-files", "-z", "-o", "-i", "--exclude-standard"])
        };
        let mut points = vec![];
        for _ in 0..4 {
            for _ in 0..dice.throw(12) {
                edit(&place.root, &outside, &mut dice);
                assert_eq!(all(&outside), theirs, "seed {seed}: the test itself reached outside");
            }
            points.push((place.take(), place.all(), ignored()));
            // Whatever was there is saved or known not to be. Anything else would look new later, and go.
            let (id, then, _) = points.last().expect("just taken");
            let files = place.copy.files(id).expect("the list");
            for name in then.keys() {
                assert!(files.at.contains_key(name.as_bytes()) || files.ignores(name.as_bytes()), "seed {seed}: {name} is not told about");
            }
        }
        for _ in 0..dice.throw(12) {
            edit(&place.root, &outside, &mut dice);
            assert_eq!(all(&outside), theirs, "seed {seed}: the test itself reached outside");
        }
        for _ in 0..4 {
            let (id, then, ignored_then) = &points[dice.throw(4) as usize];
            let (was, ignored_was) = (place.all(), ignored());
            let look = match place.copy.look(id) {
                Ok(look) => look,
                Err(why) => {
                    // Only for ignored files in the way, and then nothing has changed.
                    assert!(why.to_string().contains("in the way"), "seed {seed}: {why:#}");
                    assert_eq!(place.all(), was);
                    continue;
                }
            };
            if look.files.is_empty() {
                continue;
            }
            let (before, _) = place.copy.back(id, &look.seen, 1).unwrap_or_else(|why| panic!("seed {seed}: {why:#}"));
            place.copy.finish(&before, 1).expect("finished");
            let now = place.all();
            for (name, what) in then {
                let want = if ignored_then.contains(name) { was.get(name) } else { Some(what) };
                // An ignored file whose folder is a file again could not have been left. It was in the way above.
                assert_eq!(now.get(name), want, "seed {seed}: {name}");
            }
            for (name, what) in &now {
                if !then.contains_key(name) {
                    let kept = look.kept.iter().any(|k| k.path == *name);
                    assert!(ignored_was.contains(name) || kept, "seed {seed}: {name} is new and not told about");
                    assert_eq!(Some(what), was.get(name), "seed {seed}: {name}");
                }
            }
            if dice.throw(2) == 0 {
                place.back(&before).unwrap_or_else(|why| panic!("seed {seed}: {why:#}"));
                let again = place.all();
                let other: Vec<_> = again
                    .iter()
                    .filter(|(n, w)| was.get(*n) != Some(w))
                    .chain(was.iter().filter(|(n, _)| !again.contains_key(*n)))
                    .collect();
                assert!(other.is_empty(), "seed {seed}: forward again: {other:?}\n{look:?}");
            }
        }
        assert_eq!(all(&outside), theirs, "seed {seed}: outside the copy");
    }
}

/// Content the project had, but that nothing there refers to when Git cleans up.
#[test]
fn a_point_has_what_it_says_after_git_cleaned_up() {
    for clean in [&["gc", "--quiet", "--prune=now"][..], &["prune", "--expire=now"]] {
        gone_from_git(clean);
    }
}

fn gone_from_git(clean: &[&str]) {
    let place = place(&[("a.txt", "a")]);
    put(&place.root, "work.txt", "uncommitted work of the user");
    git(&place.root, &["add", "work.txt"]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    place.take(); // The project has the content, so it is not stored
    git(&place.root, &["reset", "--quiet"]);
    git(&place.root, clean);
    let id = place.take(); // The file is there, unchanged, and the point is made without a word
    assert!(place.copy.points().expect("points").last().expect("one").missing.is_none());
    fs::remove_file(place.root.join("work.txt")).expect("the agent deletes it");
    place.back(&id).expect("back");
    assert_eq!(fs::read(place.root.join("work.txt")).expect("there"), b"uncommitted work of the user");
}

/// Another program can be faster than the move. What it wrote is all there is of it.
#[test]
fn nothing_is_put_where_something_is() {
    let dir = tempfile::tempdir().expect("a folder");
    let [ours, theirs] = ["ours", "theirs"].map(|name| dir.path().join(name));
    let hers = || fs::read(&theirs).expect("still there") == b"theirs";
    put(dir.path(), "theirs", "theirs");
    put(dir.path(), "ours", "ours");
    let mut moves = Moves::default();
    assert!(moves.put(&ours, &theirs).is_err() && hers());
    // Neither on the way back out.
    let aside = dir.path().join("aside");
    moves.go(&ours, &aside).expect("aside");
    put(dir.path(), "ours", "theirs");
    assert!(moves.back().is_err());
    assert_eq!((fs::read(&ours).expect("there"), fs::read(&aside).expect("kept")), (b"theirs".to_vec(), b"ours".to_vec()));
    #[cfg(unix)]
    {
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("anywhere", &link).expect("a link");
        assert!(moves.put(&link, &theirs).is_err() && hers());
        moves.put(&link, &dir.path().join("moved")).expect("moved");
        assert_eq!(fs::read_link(dir.path().join("moved")).expect("a link"), Path::new("anywhere"));
        assert!(fs::symlink_metadata(&link).is_err());
    }
}

#[test]
fn what_could_not_be_saved_and_is_gone_is_told() {
    let place = place(&[("a.txt", "a")]);
    File::create(place.root.join("huge")).and_then(|f| f.set_len(LARGE + 1)).expect("large");
    let id = place.take();
    fs::remove_file(place.root.join("huge")).expect("gone");
    let look = place.copy.look(&id).expect("a look");
    assert!(look.kept.len() == 1 && look.kept[0].why.contains("gone"), "{look:?}");
}

/// Finishing one that was cut off takes the point it was on its way to, however old.
#[test]
fn a_way_back_that_was_cut_off_can_still_be_finished_after_many_messages() {
    let place = place(&[("a.txt", "a")]);
    put(&place.root, "work.txt", "first");
    let id = place.take();
    put(&place.root, "work.txt", "second");
    let look = place.copy.look(&id).expect("a look");
    place.copy.back(&id, &look.seen, 1).expect("back, but never finished");
    put(&place.root, "work.txt", "third");
    for _ in 0..MANY {
        place.take();
    }
    place.copy.tidy().expect("tidy");
    place.back(&id).expect("finished");
    assert_eq!(fs::read(place.root.join("work.txt")).expect("there"), b"first");
}

/// Git takes content for stored when there is a file for it, also one that a power cut left empty.
#[test]
fn content_that_a_power_cut_emptied_is_stored_again() {
    let place = place(&[("a.txt", "a")]);
    let empty = || {
        for folder in fs::read_dir(place.copy.store.join("objects")).expect("objects").flatten().filter(|e| e.file_name().len() == 2) {
            for object in fs::read_dir(folder.path()).expect("a folder").flatten() {
                set_mode(&object.path(), 0o644).expect("permissions");
                fs::write(object.path(), "").expect("empty");
            }
        }
    };
    let first = place.take();
    put(&place.root, "a.txt", "never committed");
    place.take();
    empty();
    let second = place.take();
    fs::remove_file(place.root.join("a.txt")).expect("gone");
    place.back(&second).expect("a new point has all of it");
    assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), b"never committed");
    empty();
    let before = place.back(&first).expect("back");
    place.back(&before).expect("forward");
    assert_eq!(fs::read(place.root.join("a.txt")).expect("there"), b"never committed");
}

/// A file is back, somebody saves in it, and then another one cannot be put in.
#[test]
fn what_is_saved_while_all_is_moved_back_stays() {
    let dir = tempfile::tempdir().expect("a folder");
    let [new, there] = ["new", "there"].map(|name| dir.path().join(name));
    put(dir.path(), "new", "from the point");
    let mut moves = Moves::default();
    moves.put(&new, &there).expect("put");
    fs::write(&there, "a line of the user").expect("saved");
    assert!(moves.back().is_err());
    assert_eq!(fs::read(&there).expect("there"), b"a line of the user");
}
