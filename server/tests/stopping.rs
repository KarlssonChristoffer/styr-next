//! The window finds the server by its lock and the port it wrote down. That has to hold until the very end.
use anyhow::{Context, Result};
use futures::{SinkExt, StreamExt};
use std::time::Duration;
use tokio::{io::AsyncReadExt, io::AsyncWriteExt, net::TcpStream};
use tokio_tungstenite::tungstenite::Message;

/// A server, the port it wrote down and its key.
async fn start(dir: &std::path::Path) -> Result<(tokio::process::Child, u16, String)> {
    let home = dir.join("styr");
    let server = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
        .envs([("STYR_HOME", home.as_os_str()), ("STYR_PORT", "0".as_ref()), ("HOME", dir.as_os_str())])
        .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
        .kill_on_drop(true)
        .spawn()?;
    let mut port = None;
    for _ in 0..400 {
        port = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse::<u16>().ok());
        if port.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Ok((server, port.context("no port")?, std::fs::read_to_string(home.join("token"))?))
}

async fn post(port: u16, key: &str, what: &str, body: &str) -> Result<()> {
    let mut to = TcpStream::connect(("127.0.0.1", port)).await?;
    let ask = format!(
        "POST /api/{what} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {key}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    to.write_all(ask.as_bytes()).await?;
    let mut said = String::new();
    to.read_to_string(&mut said).await?;
    assert!(said.starts_with("HTTP/1.1 200"), "it did not take {what}: {said}");
    Ok(())
}

async fn quit(port: u16, key: &str) -> Result<()> {
    post(port, key, "quit", "").await
}

/// While the lock is held, whoever answers on the written port is taken for Styr and gets the key. So a server that stops
/// may not let go of its port while it still holds the lock and its port is still written down.
#[tokio::test]
async fn a_stopping_server_never_vouches_for_a_port_it_has_let_go_of() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("styr");
    let (mut server, port, key) = start(dir.path()).await?;
    quit(port, &key).await?;
    for _ in 0..1000 {
        // Free for anyone from here on.
        if TcpStream::connect(("127.0.0.1", port)).await.is_err() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let held = std::fs::File::options().write(true).open(home.join("lock"))?.try_lock().is_err();
    let written = std::fs::read_to_string(home.join("port")).is_ok_and(|p| p == port.to_string());
    server.wait().await?;
    assert!(!(held && written), "the lock still vouched for a port that anyone could take");
    Ok(())
}

/// An open window sends its key with every call until it has seen its connection close. So the port may not be free for another
/// program before that.
#[tokio::test]
async fn a_stopping_server_keeps_its_port_until_every_window_is_let_go_of() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (mut server, port, key) = start(dir.path()).await?;
    let (mut window, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws")).await?;
    window.send(Message::Text(key.clone().into())).await?;
    window.next().await.context("no hello")??;
    quit(port, &key).await?;
    let since = std::time::Instant::now();
    while std::net::TcpListener::bind(("127.0.0.1", port)).is_err() {
        assert!(since.elapsed() < Duration::from_secs(20), "it never let go of its port");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let closed = async { while let Some(Ok(_)) = window.next().await {} };
    assert!(tokio::time::timeout(Duration::from_millis(100), closed).await.is_ok(), "the port was free while a window was still connected");
    server.wait().await?;
    // Whoever gets the lock next can have the port at once.
    let (_server, ..) = start(dir.path()).await?;
    Ok(())
}

/// A program an agent leaves running can hold the agent's output open. On Windows it ends only when the server does, and reading
/// that output cannot be called off there. The server may not wait for it: nobody could open Styr until it was killed.
#[tokio::test]
async fn a_stopping_server_does_not_wait_for_what_an_agent_left_running() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let (mut server, port, key) = start(dir.path()).await?;
    post(port, &key, "trust", &serde_json::json!({ "cwd": project }).to_string()).await?;
    let message =
        serde_json::json!({ "cwd": project, "uuid": uuid::Uuid::new_v4().to_string(), "text": "abandoned until go", "images": [] });
    post(port, &key, "threads", &message.to_string()).await?;
    let since = std::time::Instant::now();
    while !project.join("left").exists() {
        assert!(since.elapsed() < Duration::from_secs(20), "the agent left nothing running");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The agent itself has the time to end.
    tokio::time::sleep(Duration::from_secs(1)).await;
    quit(port, &key).await?;
    // Less than the 15 seconds that `--quit` waits.
    let ended = tokio::time::timeout(Duration::from_secs(10), server.wait()).await;
    std::fs::write(project.join("go"), "")?;
    assert!(ended.is_ok(), "the server was still waiting for a program that an agent had left running");
    let (_server, ..) = start(dir.path()).await?;
    Ok(())
}
