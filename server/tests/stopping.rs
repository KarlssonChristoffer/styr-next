//! The window finds the server by its lock and the port it wrote down. That has to hold until the very end.
use anyhow::{Context, Result};
use std::time::Duration;
use tokio::{io::AsyncReadExt, io::AsyncWriteExt, net::TcpStream};

/// While the lock is held, whoever answers on the written port is taken for Styr and gets the key. So a server that stops
/// may not let go of its port while it still holds the lock and its port is still written down.
#[tokio::test]
async fn a_stopping_server_never_vouches_for_a_port_it_has_let_go_of() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().join("styr");
    let mut server = tokio::process::Command::new(env!("CARGO_BIN_EXE_styrd"))
        .envs([("STYR_HOME", home.as_os_str()), ("STYR_PORT", "0".as_ref()), ("HOME", dir.path().as_os_str())])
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
    let port = port.context("no port")?;
    let key = std::fs::read_to_string(home.join("token"))?;
    let mut to = TcpStream::connect(("127.0.0.1", port)).await?;
    let ask = format!(
        "POST /api/quit HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {key}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    to.write_all(ask.as_bytes()).await?;
    let mut said = String::new();
    to.read_to_string(&mut said).await?;
    assert!(said.starts_with("HTTP/1.1 200"), "it did not take the request to stop");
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
