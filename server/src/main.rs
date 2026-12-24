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

/// The key every call shows. None when there is none yet, or when a crash or a full disk has left something else in its file.
/// One that cannot be read is not the same as none: it may be there again tomorrow, so it is never replaced.
fn token(dir: &Path) -> Result<Option<String>> {
    let file = dir.join("token");
    let kept = match std::fs::read(&file) {
        Ok(kept) => kept,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("Styr could not read its key {}.", file.display())),
    };
    let key = String::from_utf8(kept).unwrap_or_default().trim().to_string();
    Ok((key.len() >= 64 && key.bytes().all(|b| b.is_ascii_graphic())).then_some(key))
}

/// Makes a key, readable only by this user. It takes its place whole, so a crash or a full disk never leaves half of one.
fn new_token(dir: &Path) -> Result<String> {
    let (file, new) = (dir.join("token"), dir.join("token.new"));
    let key = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let write = || {
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
        let mut to = open.open(&new)?;
        std::io::Write::write_all(&mut to, key.as_bytes())?;
        to.sync_all()?;
        // Windows moves no file that is open.
        drop(to);
        std::fs::rename(&new, &file)
    };
    write().with_context(|| format!("Styr could not save its key {}.", file.display()))?;
    Ok(key)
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
    let lock = dir.join("lock");
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock)
        .with_context(|| format!("Styr could not open {}.", lock.display()))?;
    for _ in 0..40 {
        // A window that looks holds it for a blink.
        if file.try_lock().is_ok() {
            return Ok(file);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    anyhow::bail!("Another Styr server is using {}", dir.display())
}

/// Nobody looks for a server at the port any more. The file goes on as `used`, the sign that Styr has been used here: see
/// `refuse_emptied`. One step, so a crash leaves one of them, and it needs no room on a full disk.
fn put_away_port(dir: &Path) -> std::io::Result<()> {
    std::fs::rename(dir.join("port"), dir.join("used"))
}

/// The window reads the reason in error.txt. When that cannot be written, it reads it from this program's output.
fn tell(dir: &Path, why: &str, ours: bool) {
    use std::io::Write;
    writeln!(std::io::stdout(), "{why}").ok();
    let note = dir.join("error.txt");
    private::file(&note).ok();
    if std::fs::write(&note, why).is_ok() {
        return;
    }
    // With no room at all, what the earlier port took is enough. The file itself stays, as a sign that Styr has been used here.
    let used = dir.join("used");
    let emptied = ours && used.exists() && std::fs::File::options().write(true).truncate(true).open(&used).is_ok();
    if !emptied || std::fs::write(&note, why).is_err() {
        // An empty reason is worse than none.
        std::fs::remove_file(&note).ok();
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let dir = home()?;
    // Whether this server had the folder to itself.
    let mut ours = false;
    let served = serve(&dir, &mut ours).await;
    if let Err(e) = &served {
        tell(&dir, &format!("{e:#}"), ours);
    }
    served
}

async fn serve(dir: &Path, ours: &mut bool) -> Result<()> {
    private::folder(dir, std::env::var_os("STYR_HOME").is_some())
        .with_context(|| format!("Styr could not make its data folder {}.", dir.display()))?;
    let port: u16 = std::env::var("STYR_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(7979);
    // First of all: a second server stops here, before it touches the port file and the threads of the first.
    let held = hold(dir).await?;
    *ours = true;
    let earlier = std::fs::read_to_string(dir.join("port")).ok().and_then(|p| p.trim().parse().ok());
    // The port of an earlier server can belong to any program now. No window may be sent there while this one starts.
    if let Err(e) = put_away_port(dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e).context("Styr could not remove the port of the previous server.");
    }
    let listener = match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
        Err(e) if earlier == Some(port) => {
            // Version 0.2.0 holds no lock, so it may be what runs there. Its window and its `--quit` need the file. The lock goes
            // first: together they would vouch for whatever answers on the port.
            drop(held);
            *ours = false;
            if !dir.join("port").exists() {
                std::fs::rename(dir.join("used"), dir.join("port")).ok();
            }
            return Err(e).with_context(|| {
                format!("Port {port} is already in use, maybe by an earlier version of Styr. Stop that one first, or restart the computer.")
            });
        }
        opened => opened.with_context(|| format!("Port {port} is already in use."))?,
    };
    let port = listener.local_addr()?.port();
    #[cfg(windows)]
    if let Err(e) = tie_children() {
        eprintln!("styrd: {e:#}");
    }
    let kept = token(dir)?;
    let database = dir.join("styr.db");
    let threads =
        Threads::new(Store::open(&database)?).with_context(|| format!("Styr could not read its database {}.", database.display()))?;
    // Last of what can stop the start, so a key is only made for a database that opens.
    let replaced = dir.join("key-replaced");
    let token = match kept {
        Some(key) => key,
        None => {
            if !threads.list().await.is_empty() {
                // Before the key itself. A crash in between must not make the change a silent one.
                std::fs::write(&replaced, "").with_context(|| format!("Styr could not write {}.", replaced.display()))?;
            }
            new_token(dir)?
        }
    };
    let quit = Arc::new(tokio::sync::Notify::new());
    let dev = std::env::var("STYR_DEV_ORIGIN").ok().map(Arc::from);
    let app = api::App { threads: threads.clone(), token: token.into(), new_key: replaced.exists(), port, dev, quit: quit.clone() };
    std::fs::write(dir.join("port"), port.to_string()).context("Styr could not write down its port.")?;
    std::fs::remove_file(dir.join("error.txt")).ok();
    let server = axum::serve(listener, api::router(app));
    let stop = async {
        tokio::select! {
            _ = quit.notified() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        // While the server still has its port: the lock is held for a while yet, and vouches for the port written here.
        if let Err(e) = put_away_port(dir) {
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
    Ok(())
}
