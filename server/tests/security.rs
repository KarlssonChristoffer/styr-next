//! Rules that keep the user's computer and words safe. Each test names a rule. One that fails is a known weakness.
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use styrd::{model::Body, model::Image, store::Store, threads::Threads};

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
    let listed = json!(hub.list().await).to_string();
    hub.shut_down().await;
    assert!(ended, "the turn did not end");
    assert!(!listed.contains("outside.example"), "an address from a command's output became the thread's pull request");
    Ok(())
}
