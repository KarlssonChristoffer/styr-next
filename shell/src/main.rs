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

/// Closes the window and stops the server, for the installer. Their files are free when this returns.
fn quit(dir: &Path) {
    // The window first: it starts the server again when it loses it.
    #[cfg(windows)]
    if std::env::var_os("STYR_HOME").is_none() {
        close_windows();
    }
    let Some(port) = running(dir) else { return };
    let token = std::fs::read_to_string(dir.join("token")).unwrap_or_default();
    ask(port, "POST", "/api/quit", token.trim());
    let began = Instant::now();
    while running(dir).is_some() && began.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(500));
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
        return quit(&home());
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
