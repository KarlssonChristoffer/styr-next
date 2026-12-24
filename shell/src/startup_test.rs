//! Run the real server command from a private copy of this test executable next to styrd.exe.
use super::{home, quit, running, server};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[test]
#[ignore = "starts a private Windows server on loopback"]
fn simultaneous_starts() {
    let exe = std::env::current_exe().expect("test executable");
    if exe.file_name().is_some_and(|name| name == "startup-probe.exe") {
        assert!(std::env::var_os("STYR_HOME").is_some());
        assert_eq!(exe.parent(), Some(home().as_path()));
        if let Ok(index) = std::env::var("STYR_TEST_CALLER") {
            std::fs::write(home().join(format!("ready-{index}")), []).expect("ready");
            wait_for(|| home().join("go").exists());
            let expected: u16 = std::env::var("STYR_PORT").expect("test port").parse().expect("port number");
            assert!(server().is_ok_and(|s| s["port"] == expected && s["token"].as_str().is_some_and(|t| t.len() >= 64)));
            return;
        }
        check_startup();
        std::fs::write(home().join("passed"), []).expect("record completed probe");
        return;
    }

    // Isolate both process-wide settings and the server executable from installed copies.
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
    let dir = std::env::temp_dir().join(format!("hub-styr-start-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&dir).expect("private test directory");
    let result = run_probe(&dir, &exe);
    // Windows may still have the executable mapped briefly after shutdown.
    let began = Instant::now();
    while let Err(e) = std::fs::remove_dir_all(&dir) {
        assert!(began.elapsed() < Duration::from_secs(10), "clean up private server files: {e}");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(result.expect("run startup probe with the packaged server"));
}

pub(super) fn copy_server(dir: &Path) -> std::io::Result<PathBuf> {
    // Tauri packages the target-specific sidecar. Use that file even if Cargo's profile directory also contains styrd.exe.
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join(concat!("bin/styrd-", env!("TAURI_ENV_TARGET_TRIPLE"), ".exe"));
    let private = dir.join("styrd.exe");
    std::fs::copy(server, &private)?;
    Ok(private)
}

fn run_probe(dir: &Path, exe: &Path) -> std::io::Result<bool> {
    copy_server(dir)?;
    let probe = dir.join("startup-probe.exe");
    std::fs::copy(exe, &probe)?;
    let port = TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port();
    let result = Command::new(probe)
        .args(["--ignored", "--exact", "startup_test::simultaneous_starts", "--nocapture"])
        .env("STYR_HOME", dir)
        .env("STYR_PORT", port.to_string())
        .env("STYR_CLAUDE", dir.join("unused.exe"))
        .env_remove("STYR_DEV_ORIGIN")
        .env_remove("STYR_TEST_CALLER")
        .current_dir(dir)
        .status()?;
    Ok(result.success() && dir.join("passed").is_file())
}

fn wait_for(ready: impl Fn() -> bool) {
    let began = Instant::now();
    while !ready() {
        assert!(began.elapsed() < Duration::from_secs(15), "timed out waiting for startup");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn check_startup() {
    let port: u16 = std::env::var("STYR_PORT").expect("test port").parse().expect("port number");
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("occupy test port");
    let failed = matches!(server(), Err(why) if why.contains(&format!("Port {port} is already in use")));
    drop(listener);
    assert!(failed, "a real port collision should explain the failure");

    let caller = |index: &str| {
        Command::new(std::env::current_exe().expect("probe"))
            .args(["--ignored", "--exact", "startup_test::simultaneous_starts", "--nocapture"])
            .env("STYR_TEST_CALLER", index)
            .spawn()
            .expect("start window caller")
    };
    let mut first = caller("1");
    let mut second = caller("2");
    wait_for(|| home().join("ready-1").exists() && home().join("ready-2").exists());
    std::fs::write(home().join("go"), []).expect("release both callers");
    let a = first.wait().expect("first caller").success();
    let b = second.wait().expect("second caller").success();

    // The broken version can report two failures while its winning server is still starting.
    let began = Instant::now();
    while running(&home()).is_none() && began.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let healthy = running(&home()) == Some(port);
    quit(&home()).expect("stop the private server");
    assert!(healthy, "there must be a working server");
    assert!(a && b, "both windows must find the same server (first={a}, second={b})");
}
