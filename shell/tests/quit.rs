//! `styr --quit` as the installer runs it: the real program and its exit code. The test holds the server's lock itself, in a
//! folder of its own, so no server, port or installed Styr is involved.
use std::fs::File;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Twice as long as `--quit` waits for a server. A command that takes longer is killed, so it cannot hang or outlive the test.
const LIMIT: Duration = Duration::from_secs(30);

/// A data folder that goes away with the test.
struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("styr-quit-{}-{name}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Home(dir)
    }

    fn hold(&self) -> File {
        let file = File::options().create(true).truncate(false).write(true).open(self.0.join("lock")).unwrap();
        file.try_lock().unwrap();
        file
    }

    /// Always with STYR_HOME: without it this would stop the Styr that is installed.
    fn quit(&self) -> (Output, Duration) {
        let began = Instant::now();
        let mut child = Command::new(env!("CARGO_BIN_EXE_styr"))
            .arg("--quit")
            .env("STYR_HOME", &self.0)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let ended = loop {
            match child.try_wait() {
                Ok(None) if began.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(20)),
                ended => break ended,
            }
        };
        let took = began.elapsed();
        if !matches!(ended, Ok(Some(_))) {
            child.kill().ok();
        }
        // Reaps the command in both cases.
        let said = child.wait_with_output().unwrap();
        assert!(matches!(ended, Ok(Some(_))), "styr --quit was killed after {took:?}: {ended:?}");
        (said, took)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

#[test]
fn a_server_that_never_lets_go_is_a_failure_within_bounds() {
    let home = Home::new("stuck");
    let _held = home.hold();
    let (said, took) = home.quit();
    assert!(!said.status.success(), "reported success after {took:?} while the data folder was still locked");
    assert!(String::from_utf8_lossy(&said.stderr).contains("still using"));
}

#[test]
fn waits_for_a_starting_server_without_a_port_to_let_go() {
    let home = Home::new("starting");
    let held = home.hold();
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(1500));
        drop(held);
    });
    let (said, took) = home.quit();
    letting_go.join().unwrap();
    assert!(said.status.success());
    assert!(took >= Duration::from_millis(1500), "returned after {took:?}, before the lock was released");
}

#[test]
fn nothing_to_stop_is_a_success() {
    let home = Home::new("empty");
    assert!(home.quit().0.status.success(), "no lock file");
    drop(home.hold());
    assert!(home.quit().0.status.success(), "a lock file nobody holds");
}

#[test]
fn a_lock_that_cannot_be_checked_is_a_failure() {
    let home = Home::new("unreadable");
    std::fs::create_dir(home.0.join("lock")).unwrap();
    assert!(!home.quit().0.status.success());
}

#[test]
fn another_data_folder_is_left_alone() {
    let (home, other) = (Home::new("mine"), Home::new("other"));
    let _held = other.hold();
    let (said, took) = home.quit();
    assert!(said.status.success());
    assert!(took < Duration::from_secs(5), "waited {took:?} for a server in another folder");
}
