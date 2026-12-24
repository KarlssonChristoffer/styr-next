//! Rules that keep the user's computer and words safe. Each test names a rule. One that fails is a known weakness.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use styrd::model::{Body, Image, State};
use styrd::{store::Store, threads::Threads};

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

async fn threads(dir: &Path) -> Result<std::sync::Arc<Threads>> {
    // Every test sets the same value.
    unsafe { std::env::set_var("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude")) };
    Threads::new(Store::open(&dir.join("styr.db"))?)
}

/// One bad line from an agent must not end every other thread. The library that reads the lines has to bound how deep it
/// goes for all input, which it does from this version.
#[test]
fn the_reader_of_agent_output_bounds_its_depth() -> Result<()> {
    let lock = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock"))?;
    let lock = lock.replace("\r\n", "\n");
    let at = lock.split("name = \"serde_json\"\nversion = \"").nth(1).and_then(|l| l.split('"').next()).context("no version")?;
    let version: Vec<u32> = at.split('.').map(str::parse).collect::<Result<_, _>>()?;
    assert!(version >= vec![1, 0, 157], "serde_json {at} is older than the release that fixes RUSTSEC-2026-0650");
    Ok(())
}

/// Waits for a turn to end, and says how.
async fn ended(hub: &Threads, thread: &str) -> Result<(String, Option<String>)> {
    for _ in 0..2400 {
        // The list is small, however much the agent says.
        let working = hub.list().await.iter().any(|t| t.id == thread && t.state != State::Failed && t.state != State::Idle);
        let items = if working { vec![] } else { hub.read(thread).await?.1 };
        if let Some(end) =
            items.into_iter().find_map(|i| if let Body::Turn { result, error, .. } = i.body { Some((result, error)) } else { None })
        {
            return Ok(end);
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    anyhow::bail!("the turn did not end")
}

/// The most memory this process has used, in megabytes.
#[cfg(target_os = "linux")]
fn peak() -> Result<usize> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:")).context("no peak")?;
    Ok(line.trim().trim_end_matches(" kB").trim().parse::<usize>()? / 1024)
}

/// Whatever one agent prints, only its own thread fails, and says why. The others go on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn too_much_from_one_agent_fails_only_its_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cwd = dir.path().to_string_lossy().to_string();
    let hub = threads(dir.path()).await?;
    hub.trust(&cwd)?;
    // Works until there is a file named `go`.
    let other = hub.begin(&cwd, None, None, false, &id(), "långsamt", vec![]).await?;
    for how in ["deep", "long", "wide", "endless", "open"] {
        let thread = hub.begin(&cwd, None, None, false, &id(), &format!("too much: {how}"), vec![]).await?;
        let (result, error) = ended(&hub, &thread).await?;
        assert_eq!(result, "failed", "{how}");
        assert!(error.as_ref().is_some_and(|e| e.contains("Styr stopped the agent")), "{how}: {error:?}");
        assert!(!hub.has_engine(&thread).await, "{how}: it goes on");
        let listed = hub.list().await.into_iter().find(|t| t.id == thread).context("gone")?;
        assert_eq!(listed.state, State::Failed);
        // It is a thread like any other afterwards.
        hub.send(&thread, &id(), "hej", vec![]).await?;
        let mut state = State::Working;
        for _ in 0..800 {
            state = hub.list().await.into_iter().find(|t| t.id == thread).context("gone")?.state;
            if state == State::Idle {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(state, State::Idle, "{how}: the thread cannot go on");
    }
    // Errors are not a part of the conversation, so any amount of them is let through and forgotten.
    #[cfg(target_os = "linux")]
    let before = peak()?;
    let thread = hub.begin(&cwd, None, None, false, &id(), "too much: errors", vec![]).await?;
    assert_eq!(ended(&hub, &thread).await?, ("done".into(), None));
    #[cfg(target_os = "linux")]
    assert!(peak()? < before + 50, "{before} MB became {} MB", peak()?);

    let still = hub.list().await.into_iter().find(|t| t.id == other).context("gone")?;
    assert_eq!(still.state, State::Working, "another thread was disturbed");
    std::fs::write(dir.path().join("go"), "")?;
    assert_eq!(ended(&hub, &other).await?, ("done".into(), None));
    hub.shut_down().await;
    Ok(())
}

/// What a program writes about its errors can hold keys and private paths. The thread is kept for good and gets copied with backups.
#[tokio::test]
async fn an_agents_error_output_is_not_kept() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cwd = dir.path().to_string_lossy().to_string();
    let hub = threads(dir.path()).await?;
    hub.trust(&cwd)?;
    // The pretend agent writes "fake crash" as its error output, and ends with code 3.
    let thread = hub.begin(&cwd, None, None, false, &id(), "krasch", vec![]).await?;
    let mut end = None;
    for _ in 0..400 {
        end = hub.read(&thread).await?.1.into_iter().find_map(|i| if let Body::Turn { error, .. } = i.body { Some(error) } else { None });
        if end.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let shown = end.flatten().context("the end is not told")?;
    let listed: Value = json!(hub.list().await);
    hub.shut_down().await;
    assert!(!shown.contains("fake crash") && !listed.to_string().contains("fake crash"), "kept: {shown}");
    Ok(())
}

/// Taking back a message takes back its pictures too.
#[tokio::test]
async fn a_message_taken_back_leaves_no_picture() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let folder = dir.path().join("project");
    std::fs::create_dir(&folder)?;
    let cwd = folder.to_string_lossy().to_string();
    let hub = threads(dir.path()).await?;
    hub.trust(&cwd)?;
    let thread = hub.create(&cwd, None, None, false, "pictures").await?.id;
    // Without its folder nothing starts, so the message can be taken back.
    std::fs::remove_dir(&folder)?;
    let message = id();
    hub.send(&thread, &message, "look", vec![Image { media: "image/png".into(), bytes: b"private".to_vec() }]).await?;
    let sent =
        hub.read(&thread).await?.1.into_iter().find_map(|i| if let Body::User { images, .. } = i.body { Some(images) } else { None });
    let picture = *sent.context("no message")?.first().context("no picture")?;
    assert!(hub.store.image(picture)?.is_some());
    hub.withdraw(&thread, &message).await?;
    assert!(hub.store.image(picture)?.is_none(), "the picture is still there and can be fetched");
    // The same words and picture again are a new message, and the old ID stays used.
    let again = || vec![Image { media: "image/png".into(), bytes: b"private".to_vec() }];
    assert!(hub.send(&thread, &message, "look", again()).await.is_err());
    // Send now keeps the picture under the new ID, and taking that back removes it.
    let first = id();
    hub.send(&thread, &first, "look", again()).await?;
    hub.again(&thread, &first).await?;
    let retried = hub
        .read(&thread)
        .await?
        .1
        .into_iter()
        .find_map(|i| if let Body::User { uuid, images, .. } = i.body { Some((uuid, images)) } else { None });
    let (uuid, images) = retried.context("no message")?;
    assert!(uuid != first && hub.store.image(images[0])?.is_some(), "a retry lost the picture");
    hub.withdraw(&thread, &uuid).await?;
    assert!(hub.store.image(images[0])?.is_none());
    Ok(())
}

/// Older servers kept error output and left pictures behind. The first start removes both, and nothing else.
#[tokio::test]
async fn an_older_history_is_cleaned_once_and_only_of_that() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cwd = dir.path().to_string_lossy().to_string();
    let hub = threads(dir.path()).await?;
    let thread = hub.create(&cwd, None, None, false, "old").await.err();
    assert!(thread.is_some(), "a folder nobody trusts");
    hub.trust(&cwd)?;
    let thread = hub.create(&cwd, None, None, false, "old").await?;
    let picture = |byte: u8| Image { media: "image/png".into(), bytes: vec![byte; 5000] };
    let message = |text: &str| {
        let body = Body::User { uuid: id(), text: text.into(), images: vec![], status: "failed".into() };
        styrd::model::Item { id: 0, ts: 1, body }
    };
    let mut kept = message("kept");
    hub.store.take_message(&thread.id, &mut kept, &[picture(1), picture(2)])?;
    let Body::User { images, .. } = &kept.body else { anyhow::bail!("not a message") };
    let (kept, left) = (images.clone(), hub.store.add_image("image/png", &[3; 5000])?);
    let given = hub.store.add_image("image/png", &[4; 5000])?;
    hub.shut_down().await;
    drop(hub);

    let own = "Claude Code exited unexpectedly: exit code 1";
    let result = "API Error: 529 overloaded";
    let errors = [
        ("Claude Code exited unexpectedly: marker /private/path", None),
        ("Claude Code stängdes oväntat: marker", None),
        ("Claude Code exited unexpectedly: exit code 1\nmarker", None),
        (own, Some(own)),
        (result, Some(result)),
    ];
    let db = rusqlite::Connection::open(dir.path().join("styr.db"))?;
    let turn = "INSERT INTO items (thread, data) VALUES (?1, json_object('id', 0, 'ts', 1, 'kind', 'turn', 'ms', 0, 'result', 'failed', 'error', ?2))";
    for (error, _) in errors {
        db.execute(turn, [thread.id.as_str(), error])?;
    }
    let tool = json!({ "id": 0, "ts": 1, "kind": "tool", "tool_id": "t", "name": "Read", "input": {}, "output": "", "status": "ok", "ended": 1,
        "inside": null, "steps": 0, "images": [given] });
    db.execute("INSERT INTO items (thread, data) VALUES (?1, ?2)", [thread.id.as_str(), &tool.to_string()])?;
    db.execute("UPDATE threads SET data = json_set(data, '$.error', ?1)", [errors[0].0])?;
    // As an older server leaves it: the receipt and the picture, but no message.
    db.execute("INSERT INTO withdrawn (uuid, thread) VALUES (?1, ?2)", [id().as_str(), &thread.id])?;
    // Nothing says which pictures an unreadable row has, so none is removed while there is one.
    db.execute("INSERT INTO items (thread, data) VALUES ('another', 'broken')", [])?;
    let hub = threads(dir.path()).await?;
    assert!(hub.store.image(left)?.is_some(), "removed although a row cannot be read");
    hub.shut_down().await;
    drop(hub);
    db.execute("DELETE FROM items WHERE thread = 'another'", [])?;

    for start in 0..2 {
        let hub = threads(dir.path()).await?;
        let told: Vec<String> = hub
            .read(&thread.id)
            .await?
            .1
            .into_iter()
            .filter_map(|i| if let Body::Turn { error, .. } = i.body { error } else { None })
            .collect();
        assert_eq!(told.len(), errors.len());
        for (told, (was, stays)) in told.iter().zip(errors) {
            assert!(!told.contains("marker") && stays.is_none_or(|same| same == told), "{was} became {told}");
            assert!(told.starts_with(was.split(':').next().unwrap_or_default()), "{told}");
        }
        let listed = json!(hub.list().await).to_string();
        assert!(!listed.contains("marker") && listed.contains("exited unexpectedly"), "{listed}");
        assert!(hub.store.image(left)?.is_none(), "start {start}");
        for picture in kept.iter().chain([&given]) {
            assert!(hub.store.image(*picture)?.is_some(), "start {start}: a picture in use is gone");
        }
        hub.shut_down().await;
    }
    drop(db);
    // Nor is it left in the file, in the room the rows had.
    let bytes = std::fs::read(dir.path().join("styr.db"))?;
    assert!(!bytes.windows(6).any(|w| w == b"marker"), "the words are still in the file");
    assert!(!bytes.windows(64).any(|w| w == [3; 64]), "the picture is still in the file");
    assert!(bytes.windows(64).any(|w| w == [1; 64]));
    Ok(())
}

/// The history says at least as much as the key, so other users of the computer must not be able to read it either.
#[cfg(unix)]
#[tokio::test]
async fn only_the_user_can_read_the_history() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("styr");
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
        .envs([("STYR_HOME", home.as_os_str()), ("STYR_PORT", "0".as_ref()), ("HOME", dir.path().as_os_str())])
        .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
        .kill_on_drop(true)
        .spawn()?;
    for _ in 0..400 {
        if home.join("port").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let open = |p: &Path| -> Result<bool> { Ok(std::fs::metadata(p)?.permissions().mode() & 0o077 != 0) };
    // A closed folder is enough, and so are closed files.
    let readable = open(&home)? && open(&home.join("styr.db"))?;
    server.kill().await?;
    assert!(!readable, "others can open the folder and the history in it");
    Ok(())
}

/// Who gets into a folder the user chose is the user's decision. What Styr keeps there is still the user's own.
#[cfg(unix)]
#[test]
fn an_existing_history_is_closed_and_a_chosen_folder_is_left_as_it_is() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir()?;
    let mode = |p: &Path| -> Result<u32> { Ok(std::fs::metadata(p)?.permissions().mode() & 0o777) };
    let set = |p: &Path, mode: u32| std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode));
    let files = ["styr.db", "styr.db-wal", "styr.db-shm", "token"];
    for (chosen, folder) in [(true, 0o775), (false, 0o700)] {
        let home = dir.path().join(format!("{chosen}"));
        std::fs::create_dir(&home)?;
        set(&home, 0o775)?;
        for file in files.iter().chain([&"other"]) {
            std::fs::write(home.join(file), "")?;
            set(&home.join(file), 0o644)?;
        }
        styrd::private::folder(&home, chosen)?;
        assert_eq!(mode(&home)?, folder);
        for file in files {
            assert_eq!(mode(&home.join(file))?, 0o600, "{file}");
        }
        assert_eq!(mode(&home.join("other"))?, 0o644, "not Styr's file");
        // Nobody is let in who was not.
        set(&home.join("token"), 0o400)?;
        styrd::private::folder(&home, chosen)?;
        assert_eq!(mode(&home.join("token"))?, 0o400);
    }
    // A link in the usual place is a choice too.
    std::os::unix::fs::symlink(dir.path().join("true"), dir.path().join("link"))?;
    styrd::private::folder(&dir.path().join("link"), false)?;
    assert_eq!(mode(&dir.path().join("true"))?, 0o775);
    let new = dir.path().join("new/styr");
    styrd::private::folder(&new, true)?;
    assert_eq!(mode(&new)?, 0o700);
    styrd::private::file(&new.join("styr.db"))?;
    let store = Store::open(&new.join("styr.db"))?;
    store.trust("somewhere")?;
    for file in &files[..3] {
        assert_eq!(mode(&new.join(file))?, 0o600, "{file}");
    }
    Ok(())
}

/// What a command prints is not proof of where a pull request is. Styr shows the address as the thread's own and looks it up
/// without asking, so it has to belong to the project. This folder has no project on any server.
#[tokio::test]
async fn a_pull_request_belongs_to_the_project() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let cwd = dir.path().to_string_lossy().to_string();
    let hub = threads(dir.path()).await?;
    hub.trust(&cwd)?;
    let said = "shared tool: +gh pr create;-https://outside.example/a/b/pull/1";
    let thread = hub.begin(&cwd, None, None, false, &id(), said, vec![]).await?;
    let mut ended = false;
    for _ in 0..400 {
        ended = hub.read(&thread).await?.1.iter().any(|i| matches!(i.body, Body::Turn { .. }));
        if ended {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    // The title is the user's own words, so it has the address. The check of it goes on beside the thread.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let listed = json!(hub.list().await.into_iter().map(|t| t.pr).collect::<Vec<_>>()).to_string();
    hub.shut_down().await;
    assert!(ended, "the turn did not end");
    assert!(!listed.contains("outside.example"), "an address from a command's output became the thread's pull request");
    Ok(())
}

/// A start that is expected to fail, and what it said.
async fn refused(home: &Path, port: u16) -> Result<String> {
    let started = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
        .envs([("STYR_HOME", home.as_os_str()), ("STYR_PORT", port.to_string().as_ref())])
        .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .status();
    assert!(!tokio::time::timeout(Duration::from_secs(20), started).await??.success());
    Ok(std::fs::read_to_string(home.join("error.txt"))?)
}

/// The port of an earlier server can belong to any program now, and a window would send it the key.
#[tokio::test]
async fn the_port_of_an_earlier_server_is_gone_before_a_new_one_opens() -> Result<()> {
    let dir = tempfile::tempdir()?;
    std::fs::write(dir.path().join("port"), "1")?;
    // Stopped at its own port, so what is gone went before that.
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let said = refused(dir.path(), taken.local_addr()?.port()).await?;
    assert!(said.contains("already in use"), "{said}");
    assert!(!dir.path().join("port").exists(), "a window can still be sent to the earlier port");
    Ok(())
}

#[tokio::test]
async fn a_server_without_a_lock_can_still_be_found_after_a_refused_start() -> Result<()> {
    // Version 0.2.0 holds no lock, and may still run when a newer one starts.
    let earlier = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    let port = earlier.local_addr()?.port();
    for used in [false, true] {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("port"), port.to_string())?;
        if used {
            std::fs::write(dir.path().join("used"), "1")?;
        }
        let said = refused(dir.path(), port).await?;
        assert!(said.contains("already in use") && said.contains("earlier version"), "{said}");
        assert_eq!(std::fs::read_to_string(dir.path().join("port"))?, port.to_string(), "its window and --quit cannot find it");
        // A window trusts that port only while a server holds the lock.
        std::fs::File::open(dir.path().join("lock"))?.try_lock()?;
    }
    Ok(())
}

/// Only the server that holds the folder may say where it is.
#[tokio::test]
async fn a_refused_start_leaves_the_port_of_the_running_server() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let port = dir.path().join("port");
    std::fs::write(&port, "1")?;
    let written = std::fs::metadata(&port)?.modified()?;
    let held = std::fs::File::create(dir.path().join("lock"))?;
    held.try_lock()?;
    // Also when the port is taken, as it is by the running server itself.
    let taken = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    for wanted in [0, taken.local_addr()?.port()] {
        let said = refused(dir.path(), wanted).await?;
        assert!(said.contains("Another Styr server"), "{said}");
        assert_eq!(std::fs::read_to_string(&port)?, "1");
        assert_eq!(std::fs::metadata(&port)?.modified()?, written);
    }
    Ok(())
}
