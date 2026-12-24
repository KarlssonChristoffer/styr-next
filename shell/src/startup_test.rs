//! Run the real server command from a private copy of this test executable next to styrd.exe.
use super::{home, quit, running, server};
use std::net::TcpListener;
use std::process::Command;
use std::sync::Barrier;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[test]
#[ignore = "starts a private Windows server on loopback"]
fn simultaneous_starts() {
    let exe = std::env::current_exe().expect("test executable");
    if exe.file_name().is_some_and(|name| name == "startup-probe.exe") {
        assert!(std::env::var_os("STYR_HOME").is_some());
        assert_eq!(exe.parent(), Some(home().as_path()));
        check_startup();
        std::fs::write(home().join("passed"), []).expect("record completed probe");
        return;
    }

    // Isolate both process-wide settings and the server executable from installed copies.
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_nanos();
    let dir = std::env::temp_dir().join(format!("hub-styr-start-{}-{nonce}", std::process::id()));
    std::fs::create_dir(&dir).expect("private test directory");
    let probe = dir.join("startup-probe.exe");
    let bin = exe.parent().and_then(|d| d.parent()).expect("Cargo profile directory");
    std::fs::copy(bin.join("styrd.exe"), dir.join("styrd.exe")).expect("build styrd first");
    std::fs::copy(exe, &probe).expect("copy test executable");
    let port = TcpListener::bind(("127.0.0.1", 0)).expect("test port").local_addr().expect("local address").port();
    let result = Command::new(probe)
        .args(["--ignored", "--exact", "startup_test::simultaneous_starts", "--nocapture"])
        .env("STYR_HOME", &dir)
        .env("STYR_PORT", port.to_string())
        .env("STYR_CLAUDE", dir.join("unused.exe"))
        .env_remove("STYR_DEV_ORIGIN")
        .current_dir(&dir)
        .status();
    let passed = dir.join("passed").is_file();
    // Windows may still have the executable mapped briefly after shutdown.
    let began = Instant::now();
    while let Err(e) = std::fs::remove_dir_all(&dir) {
        assert!(began.elapsed() < Duration::from_secs(10), "clean up private server files: {e}");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(result.expect("start probe").success() && passed);
}

fn check_startup() {
    let port: u16 = std::env::var("STYR_PORT").expect("test port").parse().expect("port number");
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("occupy test port");
    let failed = matches!(server(), Err(why) if why.contains(&format!("Port {port} is already in use")));
    drop(listener);
    assert!(failed, "a real port collision should explain the failure");

    let gate = Barrier::new(2);
    let launch = || {
        gate.wait();
        server().is_ok_and(|s| s["port"] == port && s["token"].as_str().is_some_and(|t| t.len() >= 64))
    };
    let (a, b) = std::thread::scope(|scope| {
        let first = scope.spawn(launch);
        let second = launch();
        (first.join().expect("first caller"), second)
    });

    // The broken version can report two failures while its winning server is still starting.
    let began = Instant::now();
    while running(&home()).is_none() && began.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let healthy = running(&home()) == Some(port);
    quit(&home());
    assert!(healthy, "there must be a working server");
    assert!(a && b, "both windows must find the same server (first={a}, second={b})");
}
