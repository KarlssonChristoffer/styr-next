//! Styr's window. It starts the server (`styrd`) when it is not running and leaves it running when it closes, so the
//! threads go on.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn home() -> PathBuf {
    std::env::var_os("STYR_HOME").map(PathBuf::from).unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".styr"))
}

/// One small question to the server, and all it answered.
fn ask(port: u16, method: &str, path: &str, token: &str) -> Option<String> {
    let mut to = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(300)).ok()?;
    to.set_read_timeout(Some(Duration::from_millis(1000))).ok()?;
    write!(
        to,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )
    .ok()?;
    let mut said = String::new();
    to.read_to_string(&mut said).ok()?;
    Some(said)
}

/// The port the server wrote down, when it runs and answers there.
fn running(dir: &Path) -> Option<u16> {
    // Styr's server holds this file. Without that, whatever answers on the port is something else.
    if std::fs::File::options().write(true).open(dir.join("lock")).ok()?.try_lock().is_ok() {
        return None;
    }
    let port: u16 = std::fs::read_to_string(dir.join("port")).ok()?.trim().parse().ok()?;
    ask(port, "GET", "/health", "")?.contains("\"styr\"").then_some(port)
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

/// Asks the server that holds `dir` to stop, and waits until nobody holds it. The lock alone decides: a server that starts
/// holds it before it has written its port, and the port on file may be from an earlier one.
fn stop_server(dir: &Path, wait: Duration, ask: &dyn Fn(u16, &str, &str, &str) -> Option<String>) -> Result<(), String> {
    let began = Instant::now();
    let mut free_since = None;
    let mut asked = false;
    loop {
        if unheld(dir)? {
            if free_since.get_or_insert_with(Instant::now).elapsed() >= QUIT_SETTLE {
                return Ok(());
            }
            // Whoever takes it next is another server, and has not been asked.
            asked = false;
        } else {
            free_since = None;
            if began.elapsed() >= wait {
                return Err(format!("The Styr server is still using {}. Try again in a moment.", dir.display()));
            }
            asked = asked || ask_to_stop(dir, ask).is_some();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Whether no server holds the data folder. An error is not a yes.
fn unheld(dir: &Path) -> Result<bool, String> {
    let why = |e: std::io::Error| format!("Styr could not check whether its server is still using {}. {e}", dir.display());
    let file = match std::fs::File::options().write(true).open(dir.join("lock")) {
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

/// Something only when a server took the key and said yes. Nobody gets the key before it has answered as Styr.
fn ask_to_stop(dir: &Path, ask: &dyn Fn(u16, &str, &str, &str) -> Option<String>) -> Option<()> {
    let port = || std::fs::read_to_string(dir.join("port")).ok()?.trim().parse::<u16>().ok();
    let yes = |said: &String| said.starts_with("HTTP/1.1 200 ");
    let to = port()?;
    ask(to, "GET", "/health", "").filter(yes).filter(|said| said.contains("\"styr\""))?;
    // It may have stopped, or another may have taken over, while it answered.
    if port()? != to || unheld(dir).ok()? {
        return None;
    }
    let token = std::fs::read_to_string(dir.join("token")).ok().filter(|t| !t.trim().is_empty())?;
    ask(to, "POST", "/api/quit", token.trim()).filter(yes).map(|_| ())
}

/// `ask`, given up on after a while also when the other end keeps talking. The program ends soon after, and the thread with it.
fn ask_briefly(port: u16, method: &str, path: &str, token: &str) -> Option<String> {
    let (tell, told) = std::sync::mpsc::channel();
    let (method, path, token) = (method.to_string(), path.to_string(), token.to_string());
    std::thread::spawn(move || tell.send(ask(port, &method, &path, &token)));
    told.recv_timeout(Duration::from_millis(1500)).ok()?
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

fn start() -> Result<(), String> {
    let name = if cfg!(windows) { "styrd.exe" } else { "styrd" };
    let program = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(name))).ok_or("Styr could not find its own location.")?;
    let mut cmd = std::process::Command::new(&program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Without a console, and in a group of its own, so it outlives this window.
        cmd.creation_flags(0x0800_0000 | 0x0000_0200);
    }
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    cmd.spawn().map(|_| ()).map_err(|e| format!("Styr could not start the server ({}). {e}", program.display()))
}

/// Where the server is and the key to it. Starts it first when it is not running.
#[tauri::command(async)]
fn server() -> Result<serde_json::Value, String> {
    let dir = home();
    let mut port = running(&dir);
    if port.is_none() {
        std::fs::remove_file(dir.join("error.txt")).ok();
        start()?;
        let began = Instant::now();
        while port.is_none() && began.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(50));
            port = running(&dir);
            if port.is_none()
                && let Ok(why) = std::fs::read_to_string(dir.join("error.txt"))
            {
                return Err(format!("The Styr server did not start. {why}"));
            }
        }
    }
    let port = port.ok_or("The Styr server is not responding.")?;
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

fn main() {
    if std::env::args().any(|a| a == "--quit") {
        if let Err(why) = quit(&home()) {
            eprintln!("{why}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(windows)]
    if std::env::var_os("STYR_HOME").is_none() && show_open_window() {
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
        .run(tauri::generate_context!())
        .expect("Styr could not open its window");
}

#[test]
fn invalid_targets_report_errors_in_english() {
    assert_eq!(open_url("file:///example".into()).unwrap_err(), "Enter a web address starting with http:// or https://.");
    assert_eq!(open_folder("\0".into()).unwrap_err(), "Styr could not find the folder.");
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

        fn stop(&self, answer: impl Fn(u16, &str) -> Option<&'static str>) -> Result<(), String> {
            stop_server(&self.dir, Duration::from_millis(800), &|port, _, path, token| {
                self.heard.borrow_mut().push((port, path.into(), token.into()));
                answer(port, path).map(String::from)
            })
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
        assert!(server.stop(|_, path| Some(if path == "/health" { STYR } else { DONE })).is_err());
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
        std::thread::scope(|s| {
            let dir = server.dir.clone();
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                let file = std::fs::File::options().write(true).open(dir.join("lock")).unwrap();
                // As the server does: whoever looks holds it for a blink.
                while file.try_lock().is_err() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(400));
            });
            let began = Instant::now();
            assert_eq!(server.stop(|_, _| None), Ok(()));
            assert!(began.elapsed() >= Duration::from_millis(1100), "returned after {:?}", began.elapsed());
        });
    }
}
