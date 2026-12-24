//! Speech to words on this computer, with whisper.cpp. Nothing is downloaded before the user asks for it. Only the exact files
//! named here are ever run, and sound is only held in memory: it goes to the program through a pipe and is never written down.
use crate::sha256::Sha256;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};
use tokio::io::AsyncWriteExt;

/// The model that turns speech into words. This is the one place to choose another. `STYR_DICTATION_MODEL` picks one for a trial.
const MODEL: &str = "small";
const LANGUAGE: &str = "sv";
/// The sizes and sums are those the publishers show for these exact versions, which cannot change under the same address.
const MODELS: [(&str, Download); 3] = [
    (
        "small",
        Download {
            url: "https://huggingface.co/KBLab/kb-whisper-small/resolve/3564d61a42fc210ceaa55a22a96dd64478959c78/ggml-model-q5_0.bin",
            size: 175_209_680,
            sum: "6768836a51abc902e420c613153e6d418c90ea2774e913274d02ab23170225b7",
        },
    ),
    (
        "medium",
        Download {
            url: "https://huggingface.co/KBLab/kb-whisper-medium/resolve/0abe10b9d7f75d0902656e5c06c5c4d549604dc5/ggml-model-q5_0.bin",
            size: 539_212_484,
            sum: "7f8762e0ade9e0073674c0d5acae942a0b1ea98add9baa008ee89c94eaba43d0",
        },
    ),
    (
        "turbo",
        Download {
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
            size: 574_041_195,
            sum: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
        },
    ),
];
/// Tells speech from other sounds (Silero, run by whisper.cpp). Without it the model makes words of a cough or a knock.
const DETECTOR: Download = Download {
    url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v5.1.2.bin",
    size: 885_098,
    sum: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
};
/// whisper.cpp 1.9.2 for this kind of computer. None where its makers have no program ready to run.
const PROGRAM: Option<Program> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some(Program {
        archive: Download {
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.2/whisper-bin-x64.zip",
            size: 8_194_445,
            sum: "49dcc16de826f20bd53d44f947a1ae49dfa81f86cad67a64d80820cb192d674a",
        },
        inside: "Release",
        sum: "5f2de445f6600c86a1349d66f437f6749c3a8731f58e5c60afebe127510b4b76",
    })
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some(Program {
        archive: Download {
            url: "https://github.com/ggml-org/whisper.cpp/releases/download/v1.9.2/whisper-bin-ubuntu-x64.tar.gz",
            size: 9_497_583,
            sum: "46811a3ecf584307480a220b9ef5ff81b7b22dc41577cbc274ce3afc61f753b1",
        },
        inside: "whisper-bin-ubuntu-x64",
        sum: "cba7dc62e27fa320c1672b31f45395b3958bcd4be15b587321b5087836e404d0",
    })
} else {
    None
};

const RATE: usize = 16_000;
/// Half a minute of sound, which is as much as the model takes in at once.
pub const MOST: usize = 30 * RATE * 2;
const PATIENCE: Duration = Duration::from_secs(120);
/// Asks curl for one exact file, over HTTPS all the way, and to give up when nothing has come for a minute.
const CURL: [&str; 15] = [
    "-q",
    "--proto",
    "=https",
    "--proto-redir",
    "=https",
    "--tlsv1.2",
    "--fail",
    "--location",
    "--silent",
    "--show-error",
    "--connect-timeout",
    "30",
    "--speed-time",
    "60",
    "--max-filesize",
];

#[derive(Clone, Copy)]
struct Download {
    url: &'static str,
    size: u64,
    sum: &'static str,
}

#[derive(Clone, Copy)]
struct Program {
    archive: Download,
    /// The folder in the archive that has the files.
    inside: &'static str,
    /// Of every file that is kept, names included. The program loads whatever has the right name in its folder.
    sum: &'static str,
}

/// How the detector and the model looked when their sums were right. A big file is not read through again before every phrase.
type Seen = Option<[(u64, SystemTime); 2]>;

#[derive(Default)]
struct Now {
    fetching: Option<tokio::task::JoinHandle<()>>,
    error: Option<String>,
}

pub struct Dictation {
    dir: PathBuf,
    /// Somebody's own program instead of the downloaded one (`STYR_WHISPER`), as the tests have.
    own: Option<PathBuf>,
    program: Option<Program>,
    name: &'static str,
    model: Download,
    detector: Download,
    /// The system's own programs for fetching and unpacking.
    curl: PathBuf,
    tar: PathBuf,
    /// Held while the files are used or changed, so one phrase at a time.
    files: tokio::sync::Mutex<Seen>,
    now: Mutex<Now>,
}

impl Dictation {
    /// `home` is Styr's data folder.
    pub fn new(home: &Path) -> Arc<Self> {
        let asked = std::env::var("STYR_DICTATION_MODEL").unwrap_or_default();
        let find = |name: &str| MODELS.into_iter().find(|(n, _)| *n == name);
        let (name, model) = find(&asked).or_else(|| find(MODEL)).expect("MODEL is in MODELS");
        // By its full path: a program with the same name could lie in a folder that is searched first.
        let system = |name: &str| match std::env::var_os("SystemRoot") {
            Some(root) if cfg!(windows) => Path::new(&root).join("System32").join(name).with_extension("exe"),
            _ => name.into(),
        };
        Arc::new(Self {
            dir: home.join("dictation"),
            own: std::env::var_os("STYR_WHISPER").map(PathBuf::from),
            program: PROGRAM,
            name,
            model,
            detector: DETECTOR,
            curl: system("curl"),
            tar: system("tar"),
            files: Default::default(),
            now: Default::default(),
        })
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn fetching(&self) -> bool {
        self.now().fetching.as_ref().is_some_and(|f| !f.is_finished())
    }
    fn model_file(&self) -> PathBuf {
        self.dir.join(format!("{}.bin", self.name))
    }
    fn detector_file(&self) -> PathBuf {
        self.dir.join("detector.bin")
    }
    /// What is fetched besides the program, in this order.
    fn models(&self) -> [(PathBuf, Download); 2] {
        [(self.detector_file(), self.detector), (self.model_file(), self.model)]
    }
    fn program_dir(&self) -> PathBuf {
        self.dir.join("program")
    }

    /// What the window needs to know: whether it can listen, and what a download would be.
    pub async fn state(self: &Arc<Self>) -> Value {
        let Some(program) = self.program.filter(|_| self.own.is_none()) else {
            return json!({ "state": if self.own.is_some() { "ready" } else { "unsupported" } });
        };
        let mut said = json!({
            "state": "fetching",
            "model": self.name,
            "size": program.archive.size + self.detector.size + self.model.size,
            "from": [host(program.archive.url), host(self.model.url)],
        });
        if self.fetching() {
            let size = |file: &str| std::fs::metadata(self.dir.join(file)).map_or(0, |m| m.len());
            let done: u64 = self.models().iter().filter(|(file, _)| file.exists()).map(|(_, what)| what.size).sum();
            // The program comes first, and its archive is gone once it is unpacked.
            let first = if self.program_dir().exists() { program.archive.size } else { size("program.part") };
            said["got"] = json!(first + done + size("model.part"));
            return said;
        }
        let ready = self.ready(&mut *self.files.lock().await).await;
        let error = self.now().error.clone();
        said["state"] = json!(if matches!(ready, Ok(true)) { "ready" } else { "absent" });
        said["left"] = json!(std::fs::read_dir(&self.dir).is_ok_and(|mut files| files.next().is_some()));
        if let Some(e) = ready.err().map(|e| e.to_string()).or(error) {
            said["error"] = json!(e);
        }
        said
    }

    /// Whether every file is there. An error if one is not what it should be, and then nothing may run.
    async fn ready(self: &Arc<Self>, seen: &mut Seen) -> Result<bool> {
        let (it, before) = (self.clone(), *seen);
        *seen = tokio::task::spawn_blocking(move || {
            let Some(program) = it.program else { return Ok(None) };
            let models = it.models();
            if !it.program_dir().exists() || models.iter().any(|(file, _)| !file.exists()) {
                return Ok(None);
            }
            const CHANGED: &str = "The files for dictation have changed, so Styr will not run them. Download them again.";
            ensure!(folder_sum(&it.program_dir()).is_ok_and(|s| s == program.sum), CHANGED);
            let look = |file: &Path| -> Result<_> {
                let is = std::fs::metadata(file)?;
                Ok((is.len(), is.modified()?))
            };
            let looks = Some([look(&models[0].0)?, look(&models[1].0)?]);
            if looks != before {
                for (file, what) in &models {
                    ensure!(file_sum(file)? == what.sum, CHANGED);
                }
            }
            Ok(looks)
        })
        .await??;
        Ok(seen.is_some())
    }

    /// Begins the download, once the user has asked for it. `state` tells how it goes.
    pub fn install(self: &Arc<Self>) -> Result<()> {
        ensure!(self.own.is_none(), "Dictation uses a program of your own.");
        let program = self.program.context("Dictation is not available on this kind of computer.")?;
        let it = self.clone();
        let mut now = self.now();
        if now.fetching.as_ref().is_some_and(|f| !f.is_finished()) {
            return Ok(());
        }
        now.error = None;
        now.fetching = Some(tokio::spawn(async move {
            let mut seen = it.files.lock().await;
            *seen = None;
            let done = it.fetch_all(program).await;
            it.tidy();
            it.now().error = done.err().map(|e| e.to_string());
        }));
        Ok(())
    }

    /// Leaves only finished files.
    fn tidy(&self) {
        for part in ["program.part", "model.part"] {
            std::fs::remove_file(self.dir.join(part)).ok();
        }
        std::fs::remove_dir_all(self.dir.join("unpack")).ok();
    }

    async fn fetch_all(&self, program: Program) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        self.tidy();
        let home = self.program_dir();
        if !folder_sum(&home).is_ok_and(|s| s == program.sum) {
            gone(&home).await?;
            let archive = self.dir.join("program.part");
            self.fetch(program.archive, &archive).await?;
            let unpack = self.dir.join("unpack");
            std::fs::create_dir(&unpack)?;
            let mut tar = quiet(&self.tar);
            tar.arg("-xf").arg(&archive).arg("-C").arg(&unpack).stdout(Stdio::null()).stderr(Stdio::null());
            ensure!(tar.status().await.is_ok_and(|s| s.success()), "The download could not be unpacked.");
            let inside = unpack.join(program.inside);
            for file in std::fs::read_dir(&inside)? {
                let file = file?;
                if !needed(&file.file_name().to_string_lossy()) {
                    std::fs::remove_file(file.path())?;
                }
            }
            ensure!(folder_sum(&inside)? == program.sum, "The unpacked files are not the ones Styr expects, so they were removed.");
            // Before the large file: here it may turn out that the computer cannot run it.
            if !whisper(&inside.join(NAME), &inside)
                .arg("--version")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .status()
                .await
                .is_ok_and(|s| s.success())
            {
                bail!(if cfg!(windows) {
                    "The dictation program cannot start on this computer. It may need Microsoft's Visual C++ Redistributable (x64)."
                } else {
                    "The dictation program cannot start on this computer."
                });
            }
            // Windows holds on to a program's files for a moment after it has ended.
            for _ in 0..10 {
                if std::fs::rename(&inside, &home).is_ok() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            ensure!(home.exists(), "Styr could not put the dictation program in its place. Try again.");
        }
        for (model, what) in self.models() {
            let file = model.clone();
            if !tokio::task::spawn_blocking(move || file_sum(&file).is_ok_and(|s| s == what.sum)).await? {
                let part = self.dir.join("model.part");
                self.fetch(what, &part).await?;
                std::fs::rename(part, model)?;
            }
        }
        Ok(())
    }

    /// Fetches one file. It has its right size and sum, or it is an error.
    async fn fetch(&self, what: Download, to: &Path) -> Result<()> {
        let mut curl = quiet(&self.curl);
        curl.args(CURL).arg(what.size.to_string()).arg("--output").arg(to).arg(what.url).stdout(Stdio::null());
        let done = curl.output().await.context("Styr could not start curl, the system's program for downloads.")?;
        if !done.status.success() {
            let why = String::from_utf8_lossy(&done.stderr);
            bail!("The download from {} did not finish. {}", host(what.url), why.trim());
        }
        let file = to.to_path_buf();
        let right = std::fs::metadata(to).is_ok_and(|m| m.len() == what.size)
            && tokio::task::spawn_blocking(move || file_sum(&file)).await?? == what.sum;
        ensure!(right, "The file from {} is not the one Styr expects, so it was removed.", host(what.url));
        Ok(())
    }

    /// Stops a download, waits for the last words and takes away all that was fetched.
    pub async fn remove(&self) -> Result<()> {
        let fetching = self.now().fetching.take();
        if let Some(f) = fetching {
            f.abort();
            f.await.ok();
        }
        let mut seen = self.files.lock().await;
        *seen = None;
        self.now().error = None;
        gone(&self.dir).await
    }

    /// The words in `sound`: 16-bit samples, 16 000 a second. The program ends with this call, also when the window hangs up.
    pub async fn hear(self: &Arc<Self>, sound: axum::body::Bytes) -> Result<String> {
        ensure!(!sound.is_empty() && sound.len().is_multiple_of(2) && sound.len() <= MOST, "Styr cannot read this sound.");
        ensure!(!self.fetching(), "Dictation is not ready.");
        let mut seen = self.files.lock().await;
        // From the program's folder: whisper.cpp for Windows cannot open a path with other letters than ASCII, such as a user's name.
        let beside = |file: PathBuf| Path::new("..").join(file.file_name().unwrap_or_default());
        let (program, dir) = match &self.own {
            Some(own) => (own.clone(), self.dir.parent().unwrap_or(&self.dir).to_path_buf()),
            None => {
                ensure!(self.ready(&mut seen).await?, "Dictation is not ready.");
                (self.program_dir().join(NAME), self.program_dir())
            }
        };
        // Half of the computer, so that the agents have the rest.
        let threads = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 8));
        let mut cmd = whisper(&program, &dir);
        // The detector takes four threads whatever `-t` says, and threads that wait by spinning make a phrase take minutes when
        // the agents keep the processor busy.
        cmd.env("OMP_WAIT_POLICY", "passive").env("OMP_THREAD_LIMIT", threads.to_string());
        cmd.arg("-m").arg(beside(self.model_file()));
        // Short words count as speech too, and keep a little on each side.
        cmd.arg("--vad").arg("-vm").arg(beside(self.detector_file())).args(["-vspd", "100", "-vp", "100"]);
        cmd.args(["-l", LANGUAGE, "-nt", "-np", "-sns", "-bs", "5", "-t", &threads.to_string(), "-ac", &window(sound.len()).to_string()]);
        // With a name of its own the words come through the pipe. Without one the program takes "-" for a file name.
        cmd.args(["-of", "words", "-f", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn().context("The dictation program could not start.")?;
        let mut stdin = child.stdin.take().context("no input")?;
        let work = async {
            let write = async move {
                // A program that ended already says so with its exit code.
                stdin.write_all(&header(sound.len())).await.ok();
                stdin.write_all(&sound).await.ok();
                stdin.shutdown().await.ok();
            };
            tokio::join!(write, child.wait_with_output()).1
        };
        let done = tokio::time::timeout(PATIENCE, work).await.context("The dictation program took too long.")??;
        ensure!(done.status.success(), "The dictation program stopped working.");
        let words = String::from_utf8_lossy(&done.stdout).split_whitespace().collect::<Vec<_>>().join(" ");
        // For a sound without speech the model often writes only dots.
        Ok(if words.contains(char::is_alphanumeric) { words } else { String::new() })
    }
}

const NAME: &str = if cfg!(windows) { "whisper-cli.exe" } else { "whisper-cli" };

/// The program, the libraries it loads and its licence. The archive has a dozen other programs.
fn needed(name: &str) -> bool {
    name == NAME || name == "LICENSE" || ["whisper.dll", "ggml", "libwhisper.", "libggml"].iter().any(|start| name.starts_with(start))
}

fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or(url)
}

/// How much of its half minute the model looks at. Less for a short phrase, since the time follows this and not the sound.
fn window(bytes: usize) -> usize {
    // 50 steps a second, with one second to spare.
    ((bytes / 2 + RATE) * 50).div_ceil(RATE).next_multiple_of(64).clamp(256, 1500)
}

/// The start of a WAV file with one channel of 16-bit samples.
fn header(bytes: usize) -> Vec<u8> {
    let n = bytes as u32;
    let rate = RATE as u32;
    let mut h = Vec::with_capacity(44);
    h.extend(b"RIFF");
    h.extend((36 + n).to_le_bytes());
    h.extend(b"WAVEfmt ");
    h.extend(16u32.to_le_bytes());
    h.extend([1, 0, 1, 0]);
    h.extend(rate.to_le_bytes());
    h.extend((rate * 2).to_le_bytes());
    h.extend([2, 0, 16, 0]);
    h.extend(b"data");
    h.extend(n.to_le_bytes());
    h
}

/// Without a shell or a window of its own. It ends when nobody waits for it any more.
fn quiet(program: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(program);
    cmd.kill_on_drop(true).stdin(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000 | 0x0000_4000); // CREATE_NO_WINDOW, BELOW_NORMAL_PRIORITY_CLASS
    cmd
}

/// The dictation program. It gets none of the user's settings, since some of them name libraries to load.
fn whisper(program: &Path, dir: &Path) -> tokio::process::Command {
    let mut cmd = quiet(program);
    cmd.current_dir(dir).env_clear().stderr(Stdio::null());
    if let Some(root) = std::env::var_os("SystemRoot") {
        cmd.env("SystemRoot", root);
    }
    cmd
}

/// Takes a folder away. Windows holds on to a program's files for a moment after it has ended.
async fn gone(dir: &Path) -> Result<()> {
    for _ in 0..10 {
        match std::fs::remove_dir_all(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => tokio::time::sleep(Duration::from_millis(100)).await,
            _ => return Ok(()),
        }
    }
    bail!("Styr could not remove the files for dictation. They are in {}", dir.display())
}

fn add_file(sha: &mut Sha256, path: &Path) -> Result<()> {
    let mut file = std::fs::File::open(path)?;
    let mut part = vec![0; 1 << 16];
    loop {
        match file.read(&mut part)? {
            0 => return Ok(()),
            n => sha.update(&part[..n]),
        }
    }
}

fn file_sum(path: &Path) -> Result<String> {
    let mut sha = Sha256::default();
    add_file(&mut sha, path)?;
    Ok(sha.hex())
}

/// One sum for the names and contents of everything in a folder. A folder inside it is an error.
fn folder_sum(dir: &Path) -> Result<String> {
    let mut names = std::fs::read_dir(dir)?.map(|f| Ok(f?.file_name())).collect::<Result<Vec<_>>>()?;
    names.sort();
    let mut sha = Sha256::default();
    for name in names {
        let path = dir.join(&name);
        sha.update(name.to_string_lossy().as_bytes());
        sha.update(&[0]);
        sha.update(&std::fs::metadata(&path)?.len().to_le_bytes());
        add_file(&mut sha, &path)?;
    }
    Ok(sha.hex())
}

#[cfg(test)]
mod tests;
