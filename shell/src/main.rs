//! Styr's window. It starts the server (`styrd`) when it is not running and leaves it running when it closes, so the
//! threads go on.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(all(test, windows))]
mod startup_test;

fn home() -> PathBuf {
    std::env::var_os("STYR_HOME").map(PathBuf::from).unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".styr"))
}

/// How long one question may take, however the other end answers.
const ASK_WAIT: Duration = Duration::from_millis(1500);

/// One small question to the server, and all it answered.
fn ask(port: u16, method: &str, path: &str, token: &str) -> Option<String> {
    let mut to = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).ok()?;
    to.set_read_timeout(Some(Duration::from_millis(1000))).ok()?;
    write!(
        to,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    // The read timeout only limits the wait for the next bytes, so an answer that never ends needs a limit of its own.
    let began = Instant::now();
    let (mut said, mut some) = (Vec::new(), [0; 4096]);
    loop {
        match to.read(&mut some).ok()? {
            0 => return String::from_utf8(said).ok(),
            n => said.extend_from_slice(&some[..n]),
        }
        if began.elapsed() >= ASK_WAIT {
            return None;
        }
    }
}

/// The port the server wrote down, when it runs and answers there. None can also mean that it was just replaced: look again.
fn running(dir: &Path) -> Option<u16> {
    find(dir, &ask_briefly)
}

fn find(dir: &Path, ask: &dyn Fn(u16, &str, &str, &str) -> Option<String>) -> Option<u16> {
    let record = port_record(dir)?;
    let (port, _) = record;
    // Checked again after the answer: the window gives its key to this port.
    (still_there(dir, record) && healthy(&ask(port, "GET", "/health", "")?) && still_there(dir, record)).then_some(port)
}

/// Styr's server holds the lock, and the port is the one it wrote. Without both, whatever answers there is something else.
fn still_there(dir: &Path, record: PortRecord) -> bool {
    unheld(&dir.join("lock")) == Ok(false) && port_record(dir) == Some(record)
}

fn healthy(reply: &str) -> bool {
    let Some((headers, body)) = reply.split_once("\r\n\r\n") else { return false };
    headers.starts_with("HTTP/1.1 200 ")
        && serde_json::from_str::<serde_json::Value>(body)
            .is_ok_and(|data| data["styr"].as_str().is_some_and(|version| !version.trim().is_empty()))
}

/// How long `--quit` waits for the server to let go: as long as the window lets it start.
const QUIT_WAIT: Duration = Duration::from_secs(15);
/// How long the lock has to stay free: a server on its way up may not hold it yet, and one on its way out is still closing.
const QUIT_SETTLE: Duration = Duration::from_millis(500);

/// Closes the window and stops the server, for the installer. Only succeeds once the server has let go of its files.
fn quit(dir: &Path) -> Result<(), String> {
    // The window first: it starts the server again when it loses it.
    #[cfg(windows)]
    if std::env::var_os("STYR_HOME").is_none() {
        close_windows();
    }
    stop_server(dir, QUIT_WAIT, &ask_briefly)
}

/// The launcher holds startup.lock before the server owns lock. Both must stay free.
/// A replacement may take over between polls, without an observable unlocked interval.
fn stop_server(dir: &Path, wait: Duration, ask: &dyn Fn(u16, &str, &str, &str) -> Option<String>) -> Result<(), String> {
    poll_stop(dir, wait, ask, Instant::now, std::thread::sleep)
}

fn poll_stop(
    dir: &Path,
    wait: Duration,
    ask: &dyn Fn(u16, &str, &str, &str) -> Option<String>,
    now: impl Fn() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> Result<(), String> {
    let began = now();
    let mut free_since = None;
    let mut acknowledged = None;
    let startup = dir.join("startup.lock");
    let lifetime = dir.join("lock");
    loop {
        let starting = !unheld(&startup)?;
        let released = unheld(&lifetime)?;
        // A new launcher may already hold startup.lock while the previous server releases its port.
        if released {
            acknowledged = None;
        }
        if !starting && released {
            let since = *free_since.get_or_insert_with(&now);
            if now().duration_since(since) >= QUIT_SETTLE {
                return Ok(());
            }
        } else {
            free_since = None;
            if now().duration_since(began) >= wait {
                return Err(format!("The Styr server is still using {}. Try again in a moment.", dir.display()));
            }
            if !starting
                && let Some(record) = port_record(dir)
                && acknowledged != Some(record)
                && ask_to_stop(dir, record, ask).is_some()
            {
                acknowledged = Some(record);
            }
        }
        sleep(Duration::from_millis(50));
    }
}

fn unheld(path: &Path) -> Result<bool, String> {
    let why = |e: std::io::Error| format!("Styr could not check {}. {e}", path.display());
    let file = match std::fs::File::options().write(true).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(why(e)),
    };
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(e)) => Err(why(e)),
    }
}

/// The port and when it was written. Each server writes it once, after taking its lock, so a new time means a new server
/// even on the same port. Without a time only the port tells them apart.
type PortRecord = (u16, Option<std::time::SystemTime>);

fn port_record(dir: &Path) -> Option<PortRecord> {
    let mut file = std::fs::File::open(dir.join("port")).ok()?;
    let written = file.metadata().and_then(|m| m.modified()).ok();
    let mut port = String::new();
    file.read_to_string(&mut port).ok()?;
    Some((port.trim().parse().ok()?, written))
}

/// Recheck both locks and the port record after the unauthenticated health check, before sending the key.
fn ask_to_stop(dir: &Path, record: PortRecord, ask: &dyn Fn(u16, &str, &str, &str) -> Option<String>) -> Option<()> {
    let (to, _) = record;
    ask(to, "GET", "/health", "").filter(|reply| healthy(reply))?;
    let token = std::fs::read_to_string(dir.join("token")).ok().filter(|t| !t.trim().is_empty())?;
    if !unheld(&dir.join("startup.lock")).ok()? || !still_there(dir, record) {
        return None;
    }
    ask(to, "POST", "/api/quit", token.trim()).filter(|said| said.starts_with("HTTP/1.1 200 ")).map(|_| ())
}

/// `ask`, given up on after a while also when the other end keeps talking. The thread ends by itself soon after.
fn ask_briefly(port: u16, method: &str, path: &str, token: &str) -> Option<String> {
    let (tell, told) = std::sync::mpsc::channel();
    let (method, path, token) = (method.to_string(), path.to_string(), token.to_string());
    std::thread::spawn(move || tell.send(ask(port, &method, &path, &token)));
    told.recv_timeout(ASK_WAIT).ok()?
}

/// Where the window was when it closed, so it opens there again.
fn place(window: &tauri::WebviewWindow) -> Option<()> {
    let kept = std::fs::read(home().join("window.json")).ok()?;
    let kept: serde_json::Value = serde_json::from_slice(&kept).ok()?;
    let n = |k: &str| kept[k].as_i64().map(|v| v as i32);
    let (x, y, w, h) = (n("x")?, n("y")?, n("w")?, n("h")?);
    // The screen it was on may be gone.
    let seen = window.available_monitors().ok()?.iter().any(|m| {
        let (at, size) = (m.position(), m.size());
        x + 100 < at.x + size.width as i32 && x + w - 100 > at.x && y >= at.y - 20 && y + 60 < at.y + size.height as i32
    });
    if seen && w > 300 && h > 200 {
        window.set_size(tauri::PhysicalSize::new(w as u32, h as u32)).ok()?;
        window.set_position(tauri::PhysicalPosition::new(x, y)).ok()?;
        if kept["max"] == true {
            window.maximize().ok()?;
        }
    }
    Some(())
}

fn keep_place(window: &tauri::Window) -> Option<()> {
    let file = home().join("window.json");
    let max = window.is_maximized().ok()?;
    if window.is_minimized().ok()? {
        return None;
    }
    let mut kept: serde_json::Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // A maximized window keeps the size it goes back to.
    if !max || kept.is_null() {
        let (at, size) = (window.outer_position().ok()?, window.inner_size().ok()?);
        kept = serde_json::json!({ "x": at.x, "y": at.y, "w": size.width, "h": size.height });
    }
    kept["max"] = max.into();
    std::fs::write(file, kept.to_string()).ok()
}

fn start() -> Result<std::process::Child, String> {
    let name = if cfg!(windows) { "styrd.exe" } else { "styrd" };
    let program = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(name))).ok_or("Styr could not find its own location.")?;
    let mut cmd = std::process::Command::new(&program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without a console, and in a group of its own, so it outlives this window.
        cmd.creation_flags(0x0800_0000 | 0x0000_0200);
    }
    // The server only writes there why it did not start, so the pipe can close with the window.
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
    cmd.spawn().map_err(|e| format!("Styr could not start the server ({}). {e}", program.display()))
}

/// Why a server that has ended did not start, in its own words. The disk can be too full for error.txt.
fn reason(server: &mut std::process::Child, note: &Path) -> Option<String> {
    let ended = server.try_wait().ok()??;
    let mut said = String::new();
    if let Some(mut out) = server.stdout.take() {
        out.read_to_string(&mut said).ok();
    }
    if said.trim().is_empty() {
        said = std::fs::read_to_string(note).unwrap_or_default();
    }
    Some(if said.trim().is_empty() { format!("It gave no reason ({ended}).") } else { said.trim().into() })
}

// None means another process holds the lock. A file error must not look like contention.
fn try_guard(path: &Path) -> Result<Option<std::fs::File>, String> {
    let file = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| format!("Styr could not open {}. {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("Styr could not lock {}. {e}", path.display())),
    }
}

// Only the launcher holding startup.lock may clear or interpret error.txt.
// Keep the handle until the server answers or this attempt fails.
fn server_port(dir: &Path) -> Result<u16, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("Styr could not create its data folder. {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(15);
    let poll = Duration::from_millis(50);
    let timeout = "The Styr server is not responding.";
    let _guard = loop {
        if let Some(guard) = try_guard(&dir.join("startup.lock"))? {
            break guard;
        }
        if Instant::now() >= deadline {
            return Err("Another Styr window is still starting the server.".into());
        }
        std::thread::sleep(poll);
    };

    // A previous launcher may have exited while its server was opening the database.
    // Probe the lifetime lock briefly and release it before spawning styrd.
    while try_guard(&dir.join("lock"))?.is_none() {
        if let Some(port) = running(dir) {
            return Ok(port);
        }
        if Instant::now() >= deadline {
            return Err(timeout.into());
        }
        std::thread::sleep(poll);
    }
    if Instant::now() >= deadline {
        return Err(timeout.into());
    }
    let note = dir.join("error.txt");
    if let Err(e) = std::fs::remove_file(&note)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(format!("Styr could not clear the previous startup error. {e}"));
    }
    let mut server = start()?;
    while Instant::now() < deadline {
        std::thread::sleep(poll);
        if let Some(port) = running(dir) {
            return Ok(port);
        }
        if let Some(why) = reason(&mut server, &note) {
            return Err(format!("The Styr server did not start. {why}"));
        }
    }
    Err(timeout.into())
}

/// Where the server is and the key to it. Starts it first when it is not running.
#[tauri::command(async)]
fn server() -> Result<serde_json::Value, String> {
    let dir = home();
    let port = server_port(&dir)?;
    let token = std::fs::read_to_string(dir.join("token")).map_err(|e| format!("Styr could not read the server key. {e}"))?;
    Ok(serde_json::json!({ "port": port, "token": token.trim() }))
}

/// Opens a web page in the user's browser. Only web addresses: anything else could start a program.
#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) || url.chars().any(char::is_control) {
        return Err("Enter a web address starting with http:// or https://.".into());
    }
    #[cfg(windows)]
    {
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (verb, target) = (wide("open"), wide(&url));
        // SAFETY: both strings end with a zero and live until the call returns.
        unsafe {
            windows_sys::Win32::UI::Shell::ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            );
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
        std::process::Command::new(program).arg(url).spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

#[cfg(windows)]
fn close_windows() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_CLOSE};
    let class: Vec<u16> = "StyrWindow".encode_utf16().chain([0]).collect();
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        // SAFETY: the class name ends with a zero; the window handle is only used when it is one.
        unsafe {
            let window = FindWindowW(class.as_ptr(), std::ptr::null());
            if window.is_null() {
                return;
            }
            PostMessageW(window, WM_CLOSE, 0, 0);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Shows a folder in the computer's own file manager. Only folders: a file could be a program.
#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    let path = std::fs::canonicalize(&path).ok().filter(|p| p.is_dir()).ok_or("Styr could not find the folder.")?;
    let path = path.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(path).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Brings forward the window that is already open. False when there is none.
#[cfg(windows)]
fn show_open_window() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow};
    let class: Vec<u16> = "StyrWindow".encode_utf16().chain([0]).collect();
    // SAFETY: the class name ends with a zero; the window handle is only used when it is one.
    unsafe {
        let window = FindWindowW(class.as_ptr(), std::ptr::null());
        if window.is_null() {
            return false;
        }
        if IsIconic(window) != 0 {
            ShowWindow(window, SW_RESTORE);
        }
        SetForegroundWindow(window);
    }
    true
}

fn window_context(isolated: bool) -> tauri::Context<tauri::Wry> {
    let mut context = tauri::generate_context!();
    // Default startup and --quit find windows by class alone, across processes.
    if cfg!(windows) && isolated {
        for window in &mut context.config_mut().app.windows {
            window.window_classname = Some("StyrIsolatedWindow".into());
        }
    }
    context
}

fn main() {
    if std::env::args().any(|a| a == "--quit") {
        if let Err(why) = quit(&home()) {
            eprintln!("{why}");
            std::process::exit(1);
        }
        return;
    }
    let isolated = std::env::var_os("STYR_HOME").is_some();
    #[cfg(windows)]
    if !isolated && show_open_window() {
        return;
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![server, open_url, open_folder])
        .setup(|app| {
            use tauri::Manager;
            if let Some(window) = app.get_webview_window("main") {
                place(&window);
                window.show()?;
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                keep_place(window);
            }
        })
        .run(window_context(isolated))
        .expect("Styr could not open its window");
}

#[test]
fn invalid_targets_report_errors_in_english() {
    assert_eq!(open_url("file:///example".into()).unwrap_err(), "Enter a web address starting with http:// or https://.");
    assert_eq!(open_folder("\0".into()).unwrap_err(), "Styr could not find the folder.");
}

#[test]
fn tauri_defaults_reviewed_for_the_linked_version() {
    assert_eq!(
        tauri::VERSION,
        "2.12.5",
        "Check Tauri's default features against shell/Cargo.toml and tests/package.test.mjs before updating the reviewed version. Only compression should be omitted."
    );
}

#[cfg(windows)]
#[test]
fn isolated_windows_are_invisible_to_default_start_and_quit() {
    for (isolated, expected) in [(false, "StyrWindow"), (true, "StyrIsolatedWindow")] {
        let context = window_context(isolated);
        let windows = &context.config().app.windows;
        assert!(!windows.is_empty());
        for window in windows {
            assert_eq!(window.window_classname.as_deref(), Some(expected));
        }
    }
}

#[cfg(test)]
mod quit_tests {
    use super::*;
    use std::cell::RefCell;

    const STYR: &str = "HTTP/1.1 200 OK\r\n\r\n{\"styr\":\"0.3.0\"}";
    const DONE: &str = "HTTP/1.1 200 OK\r\n\r\n{}";
    const DENIED: &str = "HTTP/1.1 401 Unauthorized\r\n\r\n";

    /// A data folder whose lock the test holds, as a server would. Nothing here opens a port.
    struct Server {
        dir: PathBuf,
        lock: RefCell<Option<std::fs::File>>,
        heard: RefCell<Vec<(u16, String, String)>>,
    }

    impl Server {
        fn new(name: &str, port: Option<u16>) -> Server {
            let dir = std::env::temp_dir().join(format!("styr-stop-{}-{name}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("token"), "key\n").unwrap();
            let server = Server { dir, lock: None.into(), heard: vec![].into() };
            server.hold();
            if let Some(port) = port {
                server.write_port(port);
            }
            server
        }

        fn hold(&self) {
            let file = std::fs::File::options().create(true).truncate(false).write(true).open(self.dir.join("lock")).unwrap();
            file.try_lock().unwrap();
            *self.lock.borrow_mut() = Some(file);
        }

        fn let_go(&self) {
            self.lock.borrow_mut().take();
        }

        fn write_port(&self, port: u16) {
            std::fs::write(self.dir.join("port"), port.to_string()).unwrap();
        }

        // Make a distinct record even on file systems with coarse timestamps.
        fn rewrite_same_port(&self) {
            let (port, written) = port_record(&self.dir).unwrap();
            self.write_port(port);
            let file = std::fs::File::options().write(true).open(self.dir.join("port")).unwrap();
            file.set_modified(written.unwrap() + Duration::from_secs(2)).unwrap();
        }

        fn stop(&self, answer: impl Fn(u16, &str) -> Option<&'static str>) -> Result<(), String> {
            self.stop_with_ticks(answer, |_| {})
        }

        fn stop_with_ticks(
            &self,
            answer: impl Fn(u16, &str) -> Option<&'static str>,
            mut tick: impl FnMut(Duration),
        ) -> Result<(), String> {
            // Only polls advance time. Scheduling and disk latency cannot consume the next server's turn.
            let began = Instant::now();
            let clock = std::cell::Cell::new(began);
            let mut polls = 0;
            let ask = |port, _: &str, path: &str, token: &str| {
                self.heard.borrow_mut().push((port, path.into(), token.into()));
                answer(port, path).map(String::from)
            };
            poll_stop(
                &self.dir,
                Duration::from_millis(800),
                &ask,
                || clock.get(),
                |step| {
                    polls += 1;
                    assert!(polls <= 40, "stop loop failed to settle or time out");
                    clock.set(clock.get() + step);
                    tick(clock.get().duration_since(began));
                },
            )
        }

        /// Which ports were asked to stop, each time with the key.
        fn told_to_stop(&self) -> Vec<u16> {
            let heard = self.heard.borrow();
            assert!(heard.iter().all(|(_, path, token)| (path == "/api/quit") == (token == "key")), "the key went with another question");
            heard.iter().filter(|(_, path, _)| path == "/api/quit").map(|(port, ..)| *port).collect()
        }
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.let_go();
            std::fs::remove_dir_all(&self.dir).ok();
        }
    }

    #[test]
    fn startup_counts_as_busy_before_the_server_holds_its_lock() {
        let server = Server::new("launching", None);
        server.let_go();
        let startup = try_guard(&server.dir.join("startup.lock")).unwrap().unwrap();
        assert!(server.stop(|_, _| None).is_err(), "reported success during startup");
        drop(startup);
        assert!(server.stop(|_, _| None).is_ok());
    }

    #[test]
    fn a_port_file_is_not_acted_on_while_a_launcher_holds_startup() {
        for (name, serving) in [("launch-serving", true), ("launch-stale", false)] {
            let server = Server::new(name, Some(1));
            if !serving {
                server.let_go();
            }
            let _startup = try_guard(&server.dir.join("startup.lock")).unwrap().unwrap();
            assert!(server.stop(|_, _| Some(STYR)).is_err(), "{name}: reported success during startup");
            assert!(server.heard.borrow().is_empty(), "{name}: contacted the port during startup");
        }
    }

    #[test]
    fn a_replacement_launched_during_the_health_check_is_not_sent_a_stop() {
        let server = Server::new("launch-in-check", Some(1));
        let startup = RefCell::new(None);
        let stopped = server.stop(|_, path| {
            if path == "/health" && startup.borrow().is_none() {
                // The replacement holds both locks but has not written its port. Only startup.lock gives it away.
                server.let_go();
                *startup.borrow_mut() = Some(try_guard(&server.dir.join("startup.lock")).unwrap().unwrap());
                server.hold();
            }
            Some(if path == "/health" { STYR } else { DONE })
        });
        assert!(stopped.is_err());
        assert!(server.told_to_stop().is_empty(), "the replacement was told to stop during its launch");
        assert_eq!(server.heard.borrow().len(), 1, "the port was contacted again during the launch");
    }

    #[test]
    fn a_replacement_is_checked_afresh_once_its_launch_is_over() {
        let server = Server::new("launch-over", Some(1));
        let startup = RefCell::new(None);
        let checks = std::cell::Cell::new(0);
        let stopped = server.stop_with_ticks(
            |_, path| {
                if path == "/api/quit" {
                    server.let_go();
                    return Some(DONE);
                }
                checks.set(checks.get() + 1);
                if checks.get() == 1 {
                    server.let_go();
                    *startup.borrow_mut() = Some(try_guard(&server.dir.join("startup.lock")).unwrap().unwrap());
                    server.hold();
                }
                Some(STYR)
            },
            |at| match at.as_millis() {
                200 => server.rewrite_same_port(),
                400 => {
                    assert!(server.told_to_stop().is_empty(), "the replacement was told to stop during its launch");
                    assert_eq!(checks.get(), 1, "the port was contacted again during the launch");
                    startup.borrow_mut().take();
                }
                _ => {}
            },
        );
        assert_eq!(stopped, Ok(()));
        assert_eq!(checks.get(), 2, "the first answer came from an earlier server");
        assert_eq!(server.told_to_stop(), [1]);
    }

    #[test]
    fn a_replacement_on_a_new_port_is_checked_after_a_confirmed_stop() {
        let server = Server::new("handover", Some(1));
        let stopped = server.stop(|port, path| match (port, path) {
            (1, "/api/quit") => {
                // Both lock transitions happen between polls.
                server.let_go();
                server.hold();
                server.write_port(2);
                Some(DONE)
            }
            (2, "/api/quit") => {
                server.let_go();
                Some(DONE)
            }
            _ => Some(STYR),
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(server.told_to_stop(), [1, 2]);
    }

    #[test]
    fn a_replacement_on_the_same_port_is_stopped_after_a_missed_unlock() {
        let server = Server::new("same-port", Some(1));
        let asked = std::cell::Cell::new(0);
        let stopped = server.stop(|_, path| {
            if path == "/api/quit" {
                asked.set(asked.get() + 1);
                server.let_go();
                if asked.get() == 1 {
                    // Both lock transitions happen between polls. Only the port file's time tells the servers apart.
                    server.hold();
                    server.rewrite_same_port();
                }
                return Some(DONE);
            }
            Some(STYR)
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(server.told_to_stop(), [1, 1], "each server is asked once");
    }

    #[test]
    fn a_new_server_on_the_same_port_is_checked_before_it_gets_the_key() {
        let server = Server::new("same-port-moves", Some(1));
        let checks = std::cell::Cell::new(0);
        let stopped = server.stop(|_, path| {
            if path == "/api/quit" {
                server.let_go();
                return Some(DONE);
            }
            checks.set(checks.get() + 1);
            if checks.get() == 1 {
                server.rewrite_same_port();
            }
            Some(STYR)
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(checks.get(), 2, "the first answer came from an earlier server");
        assert_eq!(server.told_to_stop(), [1]);
    }

    #[test]
    fn a_stranger_on_a_reused_port_never_gets_the_key() {
        let server = Server::new("same-port-stranger", Some(1));
        let left = std::cell::Cell::new(false);
        let stopped = server.stop(|_, path| {
            if path == "/api/quit" {
                server.rewrite_same_port();
                left.set(true);
                return Some(DONE);
            }
            Some(if left.get() { DONE } else { STYR })
        });
        assert!(stopped.is_err());
        assert_eq!(server.told_to_stop(), [1]);
    }

    #[test]
    fn the_window_is_only_told_of_a_server_that_is_still_there_after_the_health_check() {
        let look = |server: &Server, during: &dyn Fn()| {
            find(&server.dir, &|port, method, path, token| {
                assert_eq!((port, method, path, token), (1, "GET", "/health", ""), "only an open question to the port in the file");
                during();
                Some(STYR.into())
            })
        };
        let server = Server::new("find", Some(1));
        assert_eq!(look(&server, &|| {}), Some(1));
        assert_eq!(look(&server, &|| server.rewrite_same_port()), None, "another server wrote the same port");
        assert_eq!(look(&server, &|| server.write_port(2)), None, "the server has another port");
        server.write_port(1);
        assert_eq!(look(&server, &|| std::fs::remove_file(server.dir.join("port")).unwrap()), None, "a new server has not told its port");
        server.write_port(1);
        assert_eq!(look(&server, &|| server.let_go()), None, "the server ended");
        assert_eq!(look(&server, &|| panic!("asked without a server")), None);
        // The next look finds whoever is there then.
        server.hold();
        assert_eq!(look(&server, &|| {}), Some(1));
    }

    /// It answers often enough that no single read times out, and never finishes.
    #[test]
    #[ignore = "listens on loopback"]
    fn a_program_that_never_finishes_its_answer_cannot_hold_the_window_up() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let server = Server::new("slow", Some(listener.local_addr().unwrap().port()));
        // Ends by itself, so the test fails instead of hanging.
        let slow = std::thread::spawn(move || {
            let (mut to, _) = listener.accept().unwrap();
            let began = Instant::now();
            while began.elapsed() < Duration::from_secs(6) && to.write_all(b" ").is_ok() {
                std::thread::sleep(Duration::from_millis(100));
            }
            began.elapsed()
        });
        let began = Instant::now();
        assert_eq!(running(&server.dir), None);
        assert!(began.elapsed() < Duration::from_secs(3), "the window waited {:?}", began.elapsed());
        let open = slow.join().unwrap();
        assert!(open < Duration::from_secs(4), "the question was left open for {open:?}");
    }

    /// Two real servers after each other on one loopback port. The second is up before the first request returns, so no
    /// poll can see the lock free. Windows uses the packaged sidecar. Elsewhere build styrd first.
    #[test]
    #[ignore = "starts private servers on loopback"]
    fn two_real_servers_in_a_row_on_one_port_are_both_stopped() {
        struct Running(std::process::Child);
        impl Running {
            fn exited_within(&mut self, timeout: Duration) -> std::io::Result<bool> {
                let began = Instant::now();
                while self.0.try_wait()?.is_none() {
                    if began.elapsed() >= timeout {
                        return Ok(false);
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Ok(true)
            }
        }
        impl Drop for Running {
            fn drop(&mut self) {
                self.0.kill().ok();
                // Reap even on assertion failure, without blocking or panicking again during unwinding.
                if !matches!(self.exited_within(Duration::from_secs(5)), Ok(true)) {
                    eprintln!("Could not reap private server {}", self.0.id());
                }
            }
        }
        let home = Server::new("real", None);
        home.let_go();
        let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        #[cfg(windows)]
        let styrd = startup_test::copy_server(&home.dir).expect("copy the packaged server");
        #[cfg(not(windows))]
        let styrd = {
            let exe = std::env::current_exe().unwrap();
            exe.parent().unwrap().parent().unwrap().join("styrd")
        };
        let start = || {
            let mut child = Running(
                std::process::Command::new(&styrd)
                    .env("STYR_HOME", &home.dir)
                    .env("STYR_PORT", port.to_string())
                    .env("STYR_CLAUDE", home.dir.join("unused"))
                    .env_remove("STYR_DEV_ORIGIN")
                    .spawn()
                    .expect("build styrd first"),
            );
            let began = Instant::now();
            while running(&home.dir) != Some(port) {
                assert!(child.0.try_wait().unwrap().is_none(), "the private server ended early");
                assert!(began.elapsed() < Duration::from_secs(10), "the private server did not start");
                std::thread::sleep(Duration::from_millis(20));
            }
            child
        };
        let servers = RefCell::new(vec![start()]);
        let stops = std::cell::Cell::new(0);
        let timeout = Duration::from_secs(5);
        let stopped = stop_server(&home.dir, timeout, &|to, method, path, token| {
            let said = ask_briefly(to, method, path, token);
            if path == "/api/quit" {
                stops.set(stops.get() + 1);
                if stops.get() == 1 {
                    // stop_server cannot check its deadline while this callback is running.
                    assert!(servers.borrow_mut()[0].exited_within(timeout).unwrap(), "the first server did not exit after quit");
                    servers.borrow_mut().push(start());
                }
            }
            said
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(stops.get(), 2, "each server is asked once");
        for server in servers.borrow_mut().iter_mut() {
            assert!(server.0.try_wait().unwrap().is_some(), "a server is still running");
        }
    }

    #[test]
    fn a_new_owner_can_reuse_a_port_after_an_observed_unlock() {
        let server = Server::new("reuse", Some(1));
        let mut startup = None;
        let stopped = server.stop_with_ticks(
            |_, path| {
                if path == "/health" {
                    return Some(STYR);
                }
                server.let_go();
                Some(DONE)
            },
            |at| match at.as_millis() {
                // One poll sees the free lifetime lock while a replacement is starting.
                50 => startup = Some(try_guard(&server.dir.join("startup.lock")).unwrap().unwrap()),
                100 => {
                    server.hold();
                    drop(startup.take());
                }
                _ => {}
            },
        );
        assert_eq!(stopped, Ok(()));
        assert_eq!(server.told_to_stop(), [1, 1]);
    }

    #[test]
    fn an_unidentified_replacement_never_receives_the_key() {
        let server = Server::new("unknown", Some(1));
        let stopped = server.stop(|port, path| match (port, path) {
            (1, "/api/quit") => {
                server.write_port(2);
                Some(DONE)
            }
            (2, "/health") => Some("HTTP/1.1 200 OK\r\n\r\n{\"name\":\"styr\"}"),
            _ => Some(STYR),
        });
        assert!(stopped.is_err());
        assert_eq!(server.told_to_stop(), [1]);
    }

    #[test]
    fn a_running_server_is_asked_once_and_waited_for() {
        let server = Server::new("running", Some(1));
        let stopped = server.stop(|_, path| {
            if path == "/api/quit" {
                server.let_go();
                return Some(DONE);
            }
            Some(STYR)
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(server.told_to_stop(), [1]);
    }

    #[test]
    fn a_yes_without_letting_go_is_a_failure() {
        let server = Server::new("yes", Some(1));
        let mut elapsed = Duration::ZERO;
        let stopped = server.stop_with_ticks(|_, path| Some(if path == "/health" { STYR } else { DONE }), |at| elapsed = at);
        assert!(stopped.is_err());
        assert_eq!(elapsed, Duration::from_millis(800));
        assert_eq!(server.told_to_stop(), [1]);
    }

    #[test]
    fn a_stranger_on_an_old_port_never_gets_the_key() {
        let server = Server::new("stranger", Some(1));
        assert!(server.stop(|_, _| Some(DONE)).is_err());
        assert!(server.told_to_stop().is_empty());
        assert!(server.stop(|_, _| Some("HTTP/1.1 404 Not Found\r\n\r\nno \"styr\" here")).is_err());
        assert!(server.told_to_stop().is_empty());
    }

    #[test]
    fn the_server_is_found_when_it_replaces_an_old_port() {
        let server = Server::new("replaced", Some(1));
        // Port 1 belongs to a Styr with another data folder, which turns the key away.
        let stopped = server.stop(|port, path| match (port, path) {
            (1, "/api/quit") => {
                server.write_port(2);
                Some(DENIED)
            }
            (2, "/api/quit") => {
                server.let_go();
                Some(DONE)
            }
            _ => Some(STYR),
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(server.told_to_stop(), [1, 2]);
    }

    #[test]
    fn a_server_that_stops_or_moves_while_asked_is_not_sent_the_key() {
        let server = Server::new("stops", Some(1));
        let stopped = server.stop(|_, _| {
            server.let_go();
            Some(STYR)
        });
        assert_eq!(stopped, Ok(()));
        assert!(server.told_to_stop().is_empty());

        let server = Server::new("moves", Some(1));
        let stopped = server.stop(|port, path| {
            match (port, path) {
                (1, _) => server.write_port(2),
                (_, "/api/quit") => server.let_go(),
                _ => {}
            }
            Some(STYR)
        });
        assert_eq!(stopped, Ok(()));
        assert_eq!(server.told_to_stop(), [2]);
    }

    #[test]
    fn a_server_that_starts_during_the_wait_is_stopped_too() {
        let server = Server::new("again", None);
        server.let_go();
        let mut elapsed = Duration::ZERO;
        let stopped = server.stop_with_ticks(
            |_, _| None,
            |at| {
                elapsed = at;
                match at.as_millis() {
                    200 => server.hold(),
                    600 => server.let_go(),
                    _ => {}
                }
            },
        );
        assert_eq!(stopped, Ok(()));
        assert_eq!(elapsed, Duration::from_millis(600) + QUIT_SETTLE);
    }
}
