//! Dictation through the real server, with a made-up program in place of whisper.cpp. A shell script, so not on Windows.
#![cfg(unix)]
mod common;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tempfile::TempDir;

struct Server {
    dir: TempDir,
    base: String,
    token: String,
    http: reqwest::Client,
    child: tokio::process::Child,
}

/// Notes how it was started. Then does what `mode` says, so that a test can look at it while it runs.
const PROGRAM: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo $$ > "$dir/pid.new"; mv "$dir/pid.new" "$dir/pid"
echo "$@" > "$dir/args"; env > "$dir/env"; pwd > "$dir/cwd"
wc -c > "$dir/heard"
case $(cat "$dir/mode") in
  slow) exec sleep 60;;
  bad) echo half; exit 3;;
  *) printf '\n Hej \n på dig\n';;
esac
"#;

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let began = Instant::now();
    while !ok() {
        assert!(began.elapsed() < Duration::from_secs(20), "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A process that has ended but not been collected by its parent counts as gone.
fn runs(pid: &str) -> bool {
    let out = std::process::Command::new("ps").args(["-o", "stat=", "-p", pid]).output().unwrap();
    let stat = String::from_utf8_lossy(&out.stdout);
    !stat.trim().is_empty() && !stat.trim().starts_with('Z')
}

impl Server {
    async fn start(own: bool) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let mut cmd = common::styrd();
        cmd.env("STYR_HOME", &home).env("STYR_PORT", "0").env("HOME", dir.path());
        cmd.env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude")).env("GGML_BACKEND_PATH", "/tmp/not-this");
        cmd.env_remove("STYR_WHISPER");
        if own {
            let program = dir.path().join("whisper");
            std::fs::write(&program, PROGRAM).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::write(dir.path().join("mode"), "ok").unwrap();
            cmd.env("STYR_WHISPER", program);
        }
        let child = cmd.spawn().unwrap();
        until("styrd starts", || home.join("port").exists()).await;
        let port = std::fs::read_to_string(home.join("port")).unwrap();
        let token = std::fs::read_to_string(home.join("token")).unwrap();
        Self { dir, base: format!("http://127.0.0.1:{port}/api/"), token, http: reqwest::Client::new(), child }
    }
    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.file(name)).unwrap_or_default().trim().into()
    }
    fn mode(&self, mode: &str) {
        std::fs::write(self.file("mode"), mode).unwrap();
    }
    async fn get(&self, path: &str) -> Value {
        self.http.get(format!("{}{path}", self.base)).bearer_auth(&self.token).send().await.unwrap().json().await.unwrap()
    }
    fn say(&self, sound: Vec<u8>) -> reqwest::RequestBuilder {
        self.http.post(format!("{}dictation/words", self.base)).bearer_auth(&self.token).body(sound)
    }
    async fn running(&self) -> String {
        until("the program starts", || self.file("heard").exists()).await;
        self.read("pid")
    }
}

fn files(dir: &Path) -> Vec<PathBuf> {
    let mut all = vec![];
    for f in std::fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
        if f.is_dir() { all.extend(files(&f)) } else { all.push(f) }
    }
    all
}

#[tokio::test]
async fn sound_becomes_words_and_is_not_written_down() {
    let s = Server::start(true).await;
    assert_eq!(s.get("dictation").await["state"], "ready");
    // A pattern that would be easy to find again.
    let sound = b"NEVERONDISK!".repeat(1000);
    let r = s.say(sound.clone()).send().await.unwrap();
    assert_eq!(r.status(), 200);
    assert_eq!(r.json::<Value>().await.unwrap()["words"], "Hej på dig");
    assert_eq!(s.read("heard"), (sound.len() + 44).to_string());
    let args = s.read("args");
    assert!(args.contains("-l sv") && args.ends_with("-of words -f -"), "{args}");
    assert!(args.contains("--vad -vm ") && args.contains("detector.bin"), "{args}");
    let env = s.read("env");
    assert!(!env.contains("GGML_BACKEND_PATH"));
    assert!(env.contains("OMP_WAIT_POLICY=passive") && env.contains("OMP_THREAD_LIMIT="), "{env}");
    for f in files(s.dir.path()) {
        let bytes = std::fs::read(&f).unwrap();
        for never in [&b"NEVERONDISK!"[..], "Hej på dig".as_bytes()] {
            assert!(!bytes.windows(never.len()).any(|w| w == never), "{}", f.display());
        }
    }
}

#[tokio::test]
async fn every_call_needs_the_key_and_styrs_own_window() {
    let s = Server::start(true).await;
    for (method, path) in [("GET", ""), ("POST", "/install"), ("POST", "/remove"), ("POST", "/words")] {
        let ask = |key: &str| s.http.request(method.parse().unwrap(), format!("{}dictation{path}", s.base)).bearer_auth(key).body("ab");
        assert_eq!(ask("wrong").send().await.unwrap().status(), 401, "{path}");
        assert_eq!(ask(&s.token).header("origin", "https://example.test").send().await.unwrap().status(), 403, "{path}");
        assert_eq!(ask(&s.token).header("host", "example.test").send().await.unwrap().status(), 403, "{path}");
    }
    assert!(!s.file("pid").exists(), "nothing was started");
}

#[tokio::test]
async fn too_much_sound_and_a_program_that_fails_are_errors() {
    let s = Server::start(true).await;
    assert_eq!(s.say(vec![0; 960_002]).send().await.unwrap().status(), 413);
    assert_eq!(s.say(vec![0; 3]).send().await.unwrap().status(), 400);
    assert!(!s.file("pid").exists());
    s.mode("bad");
    let r = s.say(vec![0; 3200]).send().await.unwrap();
    assert_eq!(r.status(), 400);
    assert_eq!(r.json::<Value>().await.unwrap()["error"], "The dictation program stopped working.");
}

#[tokio::test]
async fn the_program_ends_when_the_window_hangs_up_and_holds_up_nothing_meanwhile() {
    let s = Server::start(true).await;
    s.mode("slow");
    let asked = tokio::spawn(s.say(vec![0; 3200]).send());
    let pid = s.running().await;
    assert!(runs(&pid));
    let began = Instant::now();
    s.get("state").await;
    let folder = serde_json::json!({ "cwd": s.dir.path() });
    assert_eq!(s.http.post(format!("{}trust", s.base)).bearer_auth(&s.token).json(&folder).send().await.unwrap().status(), 200);
    let new = serde_json::json!({ "cwd": s.dir.path(), "text": "hej", "uuid": uuid::Uuid::now_v7().to_string() });
    assert_eq!(s.http.post(format!("{}threads", s.base)).bearer_auth(&s.token).json(&new).send().await.unwrap().status(), 200);
    assert!(began.elapsed() < Duration::from_secs(10), "{:?}", began.elapsed());
    assert!(runs(&pid));
    asked.abort();
    until("the program ends", || !runs(&pid)).await;
    s.mode("ok");
    assert_eq!(s.say(vec![0; 3200]).send().await.unwrap().status(), 200, "the next phrase is heard");
}

#[tokio::test]
async fn the_program_ends_with_the_server() {
    let mut s = Server::start(true).await;
    s.mode("slow");
    let _asked = tokio::spawn(s.say(vec![0; 3200]).send());
    let pid = s.running().await;
    assert_eq!(s.http.post(format!("{}quit", s.base)).bearer_auth(&s.token).send().await.unwrap().status(), 200);
    assert!(tokio::time::timeout(Duration::from_secs(20), s.child.wait()).await.unwrap().unwrap().success());
    until("the program ends", || !runs(&pid)).await;
}

#[tokio::test]
async fn nothing_is_there_before_the_user_asks() {
    let s = Server::start(false).await;
    let state = s.get("dictation").await;
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        assert_eq!(state["state"], "absent");
        assert_eq!(state["from"], serde_json::json!(["github.com", "huggingface.co"]));
    }
    assert_eq!(s.say(vec![0; 3200]).send().await.unwrap().status(), 400);
    assert!(!s.file("home/dictation").exists());
}

/// The real program and model, from the internet. Give the folder with sound as `SPEECH`: WAV files with 16 kHz mono speech.
/// `SPEECH=… cargo test --release -p styrd --test dictation -- --ignored --nocapture`
#[tokio::test]
#[ignore = "downloads 186 MB"]
async fn real_download_and_speech() {
    let s = Server::start(false).await;
    assert_eq!(s.http.post(format!("{}dictation/install", s.base)).bearer_auth(&s.token).send().await.unwrap().status(), 200);
    let began = Instant::now();
    loop {
        let state = s.get("dictation").await;
        if state["state"] != "fetching" {
            println!("{state} after {:?}", began.elapsed());
            assert_eq!(state["state"], "ready");
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let speech = std::env::var("SPEECH").expect("SPEECH");
    let mut all = files(Path::new(&speech));
    all.sort();
    for f in all.iter().filter(|f| f.extension().is_some_and(|e| e == "wav")) {
        let sound = std::fs::read(f).unwrap()[44..].to_vec();
        let seconds = sound.len() as f32 / 32_000.0;
        let began = Instant::now();
        let r: Value = s.say(sound).send().await.unwrap().json().await.unwrap();
        println!("{seconds:.1} s of speech took {:?}: {r}", began.elapsed());
        assert!(r["words"].as_str().is_some_and(|w| !w.is_empty()));
    }
    // Without the detector the model writes "Tack." for each of these.
    type Sound = fn(usize) -> f32;
    let sounds: [(&str, Sound); 3] = [
        ("silence", |_| 0.0),
        ("hum", |i| 900.0 * (i as f32 * 0.04).sin()),
        ("clicks", |i| 9000.0 * (-((i % 4800) as f32) / 120.0).exp() * (i as f32 * 1.7).sin()),
    ];
    for (name, sound) in sounds {
        let sound = (0..32_000).flat_map(|i| (sound(i) as i16).to_le_bytes()).collect();
        let r: Value = s.say(sound).send().await.unwrap().json().await.unwrap();
        println!("{name}: {r}");
        assert_eq!(r["words"], "", "{name}");
    }
    assert_eq!(s.http.post(format!("{}dictation/remove", s.base)).bearer_auth(&s.token).send().await.unwrap().status(), 200);
    assert!(!s.file("home/dictation").exists());
}
