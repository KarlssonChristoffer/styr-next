//! `styrd`: keeps Styr's threads going, with or without a window. The window starts it and finds it through the files in
//! its data folder.
#![cfg_attr(windows, windows_subsystem = "windows")]
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use styrd::{api, private, store::Store, threads::Threads};

/// `STYR_HOME`, else `.styr` in the user's folder.
fn home() -> Result<PathBuf> {
    match std::env::var_os("STYR_HOME") {
        Some(set) => Ok(set.into()),
        None => Ok(std::env::home_dir().context("no home folder")?.join(".styr")),
    }
}

/// The key every call shows. Made once, readable only by this user.
fn token(dir: &Path) -> Result<String> {
    let file = dir.join("token");
    if let Ok(old) = std::fs::read_to_string(&file)
        && old.trim().len() >= 64
    {
        return Ok(old.trim().into());
    }
    let new = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    std::io::Write::write_all(&mut open.open(&file)?, new.as_bytes())?;
    Ok(new)
}

/// Everything started from here ends with this program, also when it crashes.
#[cfg(windows)]
fn tie_children() -> Result<()> {
    let job = win32job::Job::create()?;
    let mut info = job.query_extended_limit_info()?;
    info.limit_kill_on_job_close();
    job.set_extended_limit_info(&info)?;
    job.assign_current_process()?;
    // Closed by Windows when the program ends, and that is the point.
    std::mem::forget(job);
    Ok(())
}

/// Held as long as this server runs. The window looks at it before it gives anyone its key: a stranger can answer on the
/// port, but not hold a file in the user's folder.
async fn hold(dir: &Path) -> Result<std::fs::File> {
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(dir.join("lock"))?;
    for _ in 0..40 {
        // A window that looks holds it for a blink.
        if file.try_lock().is_ok() {
            return Ok(file);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    anyhow::bail!("Another Styr server is using {}", dir.display())
}

/// What a server that stops lets go of last, in this order.
struct Held {
    /// The same port as the listener's, so nobody else can have it.
    _port: std::net::TcpListener,
    _lock: std::fs::File,
}

fn main() -> Result<()> {
    let dir = home()?;
    private::folder(&dir, std::env::var_os("STYR_HOME").is_some())?;
    let runtime = tokio::runtime::Runtime::new()?;
    match runtime.block_on(serve(&dir)) {
        Ok(held) => {
            // Closes every connection. A window sends its key until it sees that, so the port goes only after.
            drop(runtime);
            drop(held);
            Ok(())
        }
        Err(e) => {
            private::file(&dir.join("error.txt")).ok();
            std::fs::write(dir.join("error.txt"), format!("{e:#}")).ok();
            Err(e)
        }
    }
}

async fn serve(dir: &Path) -> Result<Held> {
    let port: u16 = std::env::var("STYR_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(7979);
    // First of all: a second server stops here, before it touches the port file and the threads of the first.
    let lock = hold(dir).await?;
    // The port of an earlier server can belong to any program now. No window may be sent there while this one starts.
    if let Err(e) = std::fs::remove_file(dir.join("port"))
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e).context("Styr could not remove the port of the previous server.");
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("Port {port} is already in use."))?;
    let port = listener.local_addr()?.port();
    let listener = listener.into_std()?;
    let held = Held { _port: listener.try_clone()?, _lock: lock };
    let listener = tokio::net::TcpListener::from_std(listener)?;
    #[cfg(windows)]
    if let Err(e) = tie_children() {
        eprintln!("styrd: {e:#}");
    }
    let token = token(dir)?;
    let history = dir.join("styr.db");
    private::file(&history)?;
    let threads = Threads::new(Store::open(&history)?)?;
    let quit = Arc::new(tokio::sync::Notify::new());
    let dev = std::env::var("STYR_DEV_ORIGIN").ok().map(Arc::from);
    let app = api::App { threads: threads.clone(), token: token.into(), port, dev, quit: quit.clone() };
    std::fs::write(dir.join("port"), port.to_string())?;
    std::fs::remove_file(dir.join("error.txt")).ok();
    let server = axum::serve(listener, api::router(app));
    let stop = async {
        tokio::select! {
            _ = quit.notified() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        // While the server still has its port: the lock is held for a while yet, and vouches for the port written here.
        if let Err(e) = std::fs::remove_file(dir.join("port")) {
            eprintln!("styrd: could not remove the port file: {e}");
        }
    };
    tokio::select! {
        r = server => r?,
        _ = stop => {}
    }
    threads.shut_down().await;
    // Lets the answer to "quit" out, and the engines go.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    Ok(held)
}
