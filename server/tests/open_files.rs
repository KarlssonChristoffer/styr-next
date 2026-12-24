//! Looking at a file an agent named: the whole program, on a loopback port and with a data folder of its own. Everything outside
//! the project says OUTSIDE, so a single way out shows, whatever name led to it.
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n not a whole picture";

struct Styr {
    _process: tokio::process::Child,
    _dir: tempfile::TempDir,
    http: reqwest::Client,
    base: String,
    token: String,
    /// The thread's folder, and the thread.
    project: PathBuf,
    id: String,
}

impl Styr {
    async fn start() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let (home, project) = (dir.path().join("home"), dir.path().join("project"));
        for (file, text) in [
            ("project/docs/plan.md", "# Plan\n"),
            ("project/src/main.rs", "fn main() {}\n"),
            ("project/.env", "KEY=hidden\n"),
            ("beside/secret.txt", "OUTSIDE\n"),
            ("project-two/secret.txt", "OUTSIDE\n"),
            ("secret.txt", "OUTSIDE\n"),
        ] {
            let file = dir.path().join(file);
            std::fs::create_dir_all(file.parent().context("a folder")?)?;
            std::fs::write(file, text)?;
        }
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir.path())
            .env("USERPROFILE", dir.path())
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", env!("CARGO_BIN_EXE_fake_claude"))
            .env_remove("STYR_DEV_ORIGIN")
            .spawn()?;
        let port = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse::<u16>().ok()) {
                    return port;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        let http = reqwest::Client::builder().no_proxy().build()?;
        let base = format!("http://127.0.0.1:{port}/api");
        let mut styr = Self { _process: process, _dir: dir, http, base, token, project, id: String::new() };
        styr.id = styr.thread(&styr.project.to_string_lossy()).await?;
        Ok(styr)
    }

    async fn thread(&self, cwd: &str) -> Result<String> {
        ensure!(self.post("/trust", &json!({ "cwd": cwd })).await?.0 == 200);
        let first = json!({ "cwd": cwd, "uuid": uuid::Uuid::new_v4().to_string(), "text": "hej" });
        let (status, made) = self.post("/threads", &first).await?;
        ensure!(status == 200, "{made}");
        Ok(made["id"].as_str().context("an id")?.into())
    }

    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Value)> {
        let answer = self.http.post(format!("{}{path}", self.base)).bearer_auth(&self.token).json(body).send().await?;
        Ok((answer.status().as_u16(), answer.json().await?))
    }

    async fn ask(&self, query: &[(&str, &str)]) -> Result<reqwest::Response> {
        let to = format!("{}/threads/{}/file", self.base, self.id);
        Ok(self.http.get(to).query(query).bearer_auth(&self.token).send().await?)
    }

    async fn open(&self, name: &str) -> Result<(u16, Value)> {
        let answer = self.ask(&[("name", name)]).await?;
        Ok((answer.status().as_u16(), answer.json().await?))
    }

    async fn found(&self, names: &[&str]) -> Result<Vec<String>> {
        let (status, said) = self.post(&format!("/threads/{}/named", self.id), &json!({ "names": names })).await?;
        ensure!(status == 200, "{said}");
        Ok(serde_json::from_value(said["found"].clone())?)
    }

    fn write(&self, name: &str, bytes: impl AsRef<[u8]>) -> Result<()> {
        Ok(std::fs::write(self.project.join(name), bytes)?)
    }
}

#[tokio::test]
async fn shows_text_and_pictures_and_only_tells_about_the_rest() -> Result<()> {
    let styr = Styr::start().await?;
    let (status, plan) = styr.open("docs/plan.md").await?;
    assert_eq!((status, &plan["kind"], &plan["text"], &plan["path"]), (200, &json!("text"), &json!("# Plan\n"), &json!("docs/plan.md")));
    assert_eq!((&plan["size"], plan["modified"].is_i64()), (&json!(7), true));
    // As a tool names it.
    let whole = styr.project.join("src").join("main.rs");
    assert_eq!(styr.open(&whole.to_string_lossy()).await?.1["text"], "fn main() {}\n");

    styr.write("shot.txt", PNG)?;
    let (_, picture) = styr.open("shot.txt").await?;
    assert_eq!((&picture["kind"], &picture["media"]), (&json!("picture"), &json!("image/png")), "told by what is in it, not by its name");
    assert!(picture["data"].as_str().is_some_and(|d| d.starts_with("iVBORw0KGgo")));

    styr.write("data.bin", b"\x00\x01\x02")?;
    styr.write("page.html", "<script>alert(1)</script>")?;
    styr.write("logo.svg", "<svg onload='alert(1)'/>")?;
    styr.write("old.txt", b"Sm\xf6rg\xe5s och mer att l\xe4sa h\xe4r i filen som sparades f\xf6r l\xe4nge sedan\r\n")?;
    styr.write("wide.txt", b"\xff\xfeh\x00i\x00")?;
    let (_, other) = styr.open("data.bin").await?;
    assert_eq!((&other["kind"], &other["size"], other.get("text")), (&json!("other"), &json!(3), None));
    for source in ["page.html", "logo.svg"] {
        assert_eq!(styr.open(source).await?.1["kind"], "text", "{source}");
    }
    let (_, old) = styr.open("old.txt").await?;
    assert_eq!((&old["kind"], &old["damaged"]), (&json!("text"), &json!(true)));
    assert_eq!(styr.open("wide.txt").await?.1["text"], "hi");

    let (status, gone) = styr.open("docs/never.md").await?;
    assert_eq!((status, &gone["kind"]), (200, &json!("gone")));
    assert_eq!(
        styr.found(&["docs/plan.md", "docs/never.md", "docs", "src/main.rs", "Node.js", ""]).await?,
        ["docs/plan.md", "src/main.rs"]
    );
    Ok(())
}

#[tokio::test]
async fn says_when_only_a_part_is_shown() -> Result<()> {
    let styr = Styr::start().await?;
    styr.write("long.log", "a line of text\n".repeat(200_000))?;
    let (_, long) = styr.open("long.log").await?;
    let text = long["text"].as_str().context("text")?;
    assert!(text.len() <= 1024 * 1024 && text.ends_with("a line of text\n"), "whole lines only");
    assert_eq!((&long["shortened"], &long["size"]), (&json!(true), &json!(3_000_000)));

    styr.write("lines.txt", "\n".repeat(200_000))?;
    let (_, lines) = styr.open("lines.txt").await?;
    assert_eq!((lines["text"].as_str().map(str::len), &lines["shortened"]), (Some(50_000), &json!(true)));

    let mut large = PNG.to_vec();
    large.resize(10 * 1024 * 1024 + 1, 0);
    styr.write("large.png", large)?;
    let (_, large) = styr.open("large.png").await?;
    assert_eq!((&large["kind"], &large["too_large"], large.get("data")), (&json!("other"), &json!(true), None));
    Ok(())
}

#[tokio::test]
async fn a_file_that_may_hold_secrets_is_not_read_before_the_user_says_so() -> Result<()> {
    let styr = Styr::start().await?;
    let (_, env) = styr.open(".env").await?;
    assert_eq!((&env["kind"], &env["size"], env.get("text")), (&json!("secret"), &json!(11), None));
    let shown: Value = styr.ask(&[("name", ".env"), ("secret", "true")]).await?.json().await?;
    assert_eq!((&shown["kind"], &shown["text"]), (&json!("text"), &json!("KEY=hidden\n")));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(".env", styr.project.join("notes.txt"))?;
        assert_eq!(styr.open("notes.txt").await?.1["kind"], "secret", "another name for it changes nothing");
        styr.write("shared", "KEY=hidden\n")?;
        std::os::unix::fs::symlink("shared", styr.project.join("prod.env"))?;
        assert_eq!(styr.open("prod.env").await?.1["kind"], "secret", "nor does a link with such a name to an ordinary one");
    }
    Ok(())
}

/// What the view asks every other second.
#[tokio::test]
async fn tells_that_a_file_changed_or_went_without_sending_it_again() -> Result<()> {
    let styr = Styr::start().await?;
    let facts = async || -> Result<Value> { Ok(styr.ask(&[("name", "docs/plan.md"), ("facts", "true")]).await?.json().await?) };
    let first = styr.open("docs/plan.md").await?.1;
    let same = facts().await?;
    assert_eq!((&same["stamp"], same.get("text")), (&first["stamp"], None));
    std::fs::File::options()
        .append(true)
        .open(styr.project.join("docs/plan.md"))?
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(5))?;
    assert_ne!(facts().await?["stamp"], first["stamp"]);
    std::fs::remove_file(styr.project.join("docs/plan.md"))?;
    assert_eq!(facts().await?["kind"], "gone");
    Ok(())
}

#[tokio::test]
async fn an_answer_needs_the_key_and_is_never_a_page() -> Result<()> {
    let styr = Styr::start().await?;
    styr.write("page.html", "<script>alert(1)</script>")?;
    styr.write("shot.png", PNG)?;
    let file = format!("{}/threads/{}/file?name=shot.png", styr.base, styr.id);
    let named = format!("{}/threads/{}/named", styr.base, styr.id);
    assert_eq!(styr.http.get(&file).send().await?.status(), 401);
    assert_eq!(styr.http.get(format!("{file}&token={}", styr.token)).send().await?.status(), 401);
    assert_eq!(styr.http.post(&named).json(&json!({ "names": ["shot.png"] })).send().await?.status(), 401);
    for origin in ["https://example.com", "null"] {
        assert_eq!(styr.http.get(&file).bearer_auth(&styr.token).header("origin", origin).send().await?.status(), 403);
    }
    for name in ["page.html", "shot.png", "docs/plan.md", "../secret.txt", "missing"] {
        let answer = styr.ask(&[("name", name)]).await?;
        let head = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        assert_eq!(head("content-type"), "application/json", "{name}");
        assert_eq!(head("x-content-type-options"), "nosniff");
        assert_eq!(head("content-disposition"), "attachment");
        assert_eq!(head("content-security-policy"), "default-src 'none'; sandbox");
        assert_eq!(head("cache-control"), "no-store");
    }
    Ok(())
}

#[tokio::test]
async fn too_many_or_too_long_names_are_turned_away() -> Result<()> {
    let styr = Styr::start().await?;
    let many = vec!["docs/plan.md"; 201];
    assert_eq!(styr.post(&format!("/threads/{}/named", styr.id), &json!({ "names": many })).await?.0, 400);
    assert_eq!(styr.found(&[&"a/".repeat(5000)]).await?, [""; 0]);
    assert_eq!(styr.http.get(format!("{}/threads/none/file?name=a", styr.base)).bearer_auth(&styr.token).send().await?.status(), 400);
    Ok(())
}

#[tokio::test]
async fn an_ssh_thread_never_reaches_this_computers_files() -> Result<()> {
    let mut styr = Styr::start().await?;
    // The same path is here too, which is the point.
    let here = styr.project.to_string_lossy().replace('\\', "/");
    let remote = format!("ssh://example.invalid{}{here}", if here.starts_with('/') { "" } else { "/" });
    styr.id = styr.thread(&remote).await?;
    for name in ["docs/plan.md".to_string(), format!("{here}/docs/plan.md"), format!("{remote}/docs/plan.md")] {
        let (status, said) = styr.open(&name).await?;
        assert_eq!(status, 400);
        assert_eq!(said["error"], "Files on another machine cannot be opened here yet.");
        assert_eq!(styr.found(&[&name]).await?, [""; 0]);
    }
    Ok(())
}

/// Also a request that makes no sense, which never gets as far as looking for a file.
#[tokio::test]
async fn a_malformed_request_gets_the_same_kind_of_answer() -> Result<()> {
    let styr = Styr::start().await?;
    let at = |end: &str| format!("{}/threads/{}/{end}", styr.base, styr.id);
    let asked = [
        styr.http.get(at("file")),
        styr.http.get(at("file?name=a&secret=<script>")),
        styr.http.post(at("named")).body("<script>"),
        styr.http.post(at("named")).json(&json!({ "names": 1 })),
        styr.http.post(at("file?name=a")),
        styr.http.get(at("named")),
    ];
    for ask in asked {
        let answer = ask.bearer_auth(&styr.token).send().await?;
        let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
        assert!((400..500).contains(&status), "{status}");
        assert_eq!(headers.get("x-content-type-options").and_then(|v| v.to_str().ok()), Some("nosniff"), "{status}");
        assert_eq!(headers.get("content-security-policy").and_then(|v| v.to_str().ok()), Some("default-src 'none'; sandbox"));
        let said: Value = answer.json().await.with_context(|| format!("{status} is JSON"))?;
        assert_eq!(said["code"], "malformed");
        assert!(!said.to_string().contains("script"), "nothing comes back as it was sent");
    }
    Ok(())
}

/// A window can tell refusals apart without reading the words, which may change.
#[tokio::test]
async fn every_refusal_has_a_code() -> Result<()> {
    let mut styr = Styr::start().await?;
    for (name, code) in [("../secret.txt", "outside"), ("docs", "not_a_file")] {
        assert_eq!(styr.open(name).await?.1["code"], code, "{name}");
    }
    let many = styr.post(&format!("/threads/{}/named", styr.id), &json!({ "names": vec!["a"; 201] })).await?.1;
    assert_eq!(many["code"], "too_many");
    styr.id = styr.thread("ssh://example.invalid/tmp").await?;
    assert_eq!(styr.open("a").await?.1["code"], "remote");
    styr.id = "none".into();
    assert_eq!(styr.open("a").await?.1["code"], "no_thread");
    Ok(())
}

/// What a window needs to know about limits and formats comes with the file, so that no rule is written twice.
#[tokio::test]
async fn limits_and_formats_come_with_the_file() -> Result<()> {
    let styr = Styr::start().await?;
    assert_eq!(styr.open("docs/plan.md").await?.1["markdown"], true);
    assert_eq!(styr.open("src/main.rs").await?.1["markdown"], false);
    let mut large = PNG.to_vec();
    large.resize(10 * 1024 * 1024 + 1, 0);
    styr.write("large.png", &large)?;
    assert_eq!(styr.open("large.png").await?.1["limit"], 10 * 1024 * 1024);
    large.pop();
    styr.write("large.png", &large)?;
    assert_eq!(styr.open("large.png").await?.1["kind"], "picture", "exactly the limit");
    styr.write("long.txt", "a".repeat(1024 * 1024))?;
    assert_eq!(styr.open("long.txt").await?.1["shortened"], false, "exactly the limit");
    Ok(())
}

#[tokio::test]
async fn many_large_pictures_at_once_all_arrive() -> Result<()> {
    let styr = Styr::start().await?;
    let mut large = PNG.to_vec();
    large.resize(4 * 1024 * 1024, 0);
    styr.write("large.png", large)?;
    let all = futures::future::join_all((0..12).map(|_| styr.open("large.png"))).await;
    for one in all {
        assert_eq!(one?.1["kind"], "picture");
    }
    Ok(())
}

fn outside(said: &Value) -> bool {
    said.to_string().contains("OUTSIDE") || said.to_string().contains("T1VUU0lERQ")
}

#[tokio::test]
async fn ways_out_of_the_folder_are_refused() -> Result<()> {
    let styr = Styr::start().await?;
    let up = styr.project.parent().context("a folder")?.to_string_lossy().into_owned();
    let inside = styr.project.to_string_lossy().into_owned();
    let mut names: Vec<String> = [
        "../secret.txt",
        "docs/../../secret.txt",
        "./../secret.txt",
        "docs/../docs/plan.md",
        "..",
        ".",
        "/",
        "//",
        "~/secret.txt",
        "/etc/passwd",
        "//etc/passwd",
        "/proc/self/environ",
        "/dev/zero",
        "file:///etc/passwd",
        "C:\\Windows\\win.ini",
        "C:secret.txt",
        "\\\\localhost\\C$\\Windows\\win.ini",
        "\\\\.\\pipe\\styr",
        "\\\\?\\C:\\Windows\\win.ini",
        "docs/plan.md\0",
        "docs\n/plan.md",
    ]
    .map(String::from)
    .to_vec();
    names.push(format!("{up}/secret.txt"));
    names.push(format!("{inside}/../secret.txt"));
    // Begins with the same letters as the project.
    names.push(format!("{inside}-two/secret.txt"));
    names.push(inside);
    let all: Vec<&str> = names.iter().map(String::as_str).collect();
    assert_eq!(styr.found(&all).await?, [""; 0]);
    for name in &names {
        let (status, said) = styr.open(name).await?;
        assert!(!outside(&said) && (status == 400 || said["kind"] == "gone"), "{name:?}: {status} {said}");
    }
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn links_work_inside_the_folder_and_never_lead_out() -> Result<()> {
    use std::os::unix::fs::symlink;
    let styr = Styr::start().await?;
    let (project, up) = (&styr.project, styr.project.parent().context("a folder")?);
    symlink("docs/plan.md", project.join("PLAN.md"))?;
    symlink(project.join("docs"), project.join("notes"))?;
    symlink("../src/../docs/plan.md", project.join("src/plan.md"))?;
    let good = ["PLAN.md", "notes/plan.md", "src/plan.md"];
    assert_eq!(styr.found(&good).await?, good);
    for name in good {
        let (_, said) = styr.open(name).await?;
        assert_eq!((&said["text"], &said["path"]), (&json!("# Plan\n"), &json!("docs/plan.md")), "{name}");
    }

    symlink("../secret.txt", project.join("a"))?;
    symlink(up.join("secret.txt"), project.join("b"))?;
    symlink("..", project.join("c"))?;
    symlink(up.join("beside"), project.join("d"))?;
    symlink("a", project.join("e"))?;
    symlink("loop", project.join("loop"))?;
    symlink("/dev/zero", project.join("f"))?;
    symlink("/proc/self/environ", project.join("g"))?;
    symlink("../project/docs/plan.md", project.join("h"))?;
    symlink(format!("{}-two/secret.txt", project.display()), project.join("i"))?;
    symlink("nothing", project.join("j"))?;
    let bad = ["a", "b", "c/secret.txt", "d/secret.txt", "e", "loop", "f", "g", "h", "i", "j", "c/project/docs/plan.md"];
    assert_eq!(styr.found(&bad).await?, [""; 0]);
    for name in bad {
        let (status, said) = styr.open(name).await?;
        assert!(!outside(&said) && (status == 400 || said["kind"] == "gone"), "{name}: {status} {said}");
    }
    // Never says what is there: a file and nothing at all look the same.
    symlink("../missing.txt", project.join("k"))?;
    assert_eq!(styr.open("a").await?, styr.open("k").await?);

    // The whole folder is swapped for a link to somewhere the user never approved.
    std::fs::rename(project, up.join("moved"))?;
    symlink(up.join("beside"), project)?;
    let (status, said) = styr.open("secret.txt").await?;
    assert!(status == 400 && !outside(&said), "{said}");
    assert_eq!(styr.found(&["secret.txt"]).await?, [""; 0]);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_pipe_or_a_socket_neither_opens_nor_hangs() -> Result<()> {
    let styr = Styr::start().await?;
    ensure!(std::process::Command::new("mkfifo").arg(styr.project.join("pipe")).status()?.success());
    let _socket = std::os::unix::net::UnixListener::bind(styr.project.join("socket"))?;
    assert_eq!(styr.found(&["pipe", "socket"]).await?, [""; 0]);
    for name in ["pipe", "socket", "docs"] {
        let (status, _) = tokio::time::timeout(Duration::from_secs(10), styr.open(name)).await.context("it hung")??;
        assert_eq!(status, 400, "{name}");
    }
    Ok(())
}

/// The same with what Windows has instead: junctions, which need no special right to make, and other ways to write a name.
#[cfg(windows)]
#[tokio::test]
async fn junctions_streams_and_devices_never_lead_out() -> Result<()> {
    let styr = Styr::start().await?;
    let (project, up) = (&styr.project, styr.project.parent().context("a folder")?);
    let junction = |name: &str, to: &std::path::Path| -> Result<()> {
        let made = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(project.join(name)).arg(to).output()?;
        ensure!(made.status.success(), "mklink: {}", String::from_utf8_lossy(&made.stderr));
        Ok(())
    };
    junction("notes", &project.join("docs"))?;
    junction("out", &up.join("beside"))?;
    junction("two", &up.join("project-two"))?;
    junction("up", up)?;
    std::fs::write(project.join("docs").join("plan.md:hidden"), "in a stream of its own")?;
    let whole = project.join("docs").join("plan.md").to_string_lossy().into_owned();
    let good = [r"docs\plan.md", "DOCS/PLAN.MD", r"notes\plan.md", &whole, &whole.to_uppercase()];
    assert_eq!(styr.found(&good).await?, good);
    for name in good {
        assert_eq!(styr.open(name).await?.1["text"], "# Plan\n", "{name}");
    }
    let stream = format!("{whole}:hidden");
    let bad = [
        r"out\secret.txt",
        "two/secret.txt",
        r"up\secret.txt",
        "docs/plan.md:hidden",
        "docs/plan.md::$DATA",
        &stream,
        "NUL",
        "docs/con",
        "docs/plan.md.",
    ];
    assert_eq!(styr.found(&bad).await?, [""; 0]);
    for name in bad {
        let (status, said) = styr.open(name).await?;
        assert!(status == 400 && !outside(&said), "{name}: {status} {said}");
    }
    Ok(())
}

/// The user is asked before the common places where tools keep keys, not only for the names that say so.
#[tokio::test]
async fn common_files_with_keys_are_not_read_before_the_user_says_so() -> Result<()> {
    let styr = Styr::start().await?;
    let mut shown = Vec::new();
    for name in [
        ".claude/.credentials.json",
        ".claude.json",
        ".envrc",
        ".env-production",
        ".env~",
        ".dev.vars",
        ".docker/config.json",
        ".kube/config",
        "kubeconfig",
        ".config/gh/hosts.yml",
        ".my.cnf",
        ".vault-token",
        "id_ed25519_work",
        "id_rsa.bak",
        "terraform.tfstate.backup",
        "client_secret.json",
        "service-account.json",
        "passwords.txt",
        "local.settings.json",
        ".git-credentials.bak",
        "server.key.bak",
        "server.key.1",
        "oauth_creds.json",
        "clientSecret.json",
        "accessToken.txt",
        "deploy_key",
        "myapp-firebase-adminsdk-x.json",
        ".terraformrc",
        ".m2/settings.xml",
        ".config/op/config",
        "secrets/db.txt",
    ] {
        let file = styr.project.join(name);
        std::fs::create_dir_all(file.parent().context("a folder")?)?;
        std::fs::write(file, "KEY=hidden\n")?;
        if styr.open(name).await?.1["kind"] != "secret" {
            shown.push(name);
        }
    }
    assert_eq!(shown, [""; 0], "shown without asking");
    Ok(())
}

/// The thread can be in such a folder itself, and then the names in it say nothing.
#[tokio::test]
async fn a_thread_in_a_folder_of_keys_is_asked_about_too() -> Result<()> {
    let mut styr = Styr::start().await?;
    let folder = styr.project.join(".docker");
    std::fs::create_dir(&folder)?;
    std::fs::write(folder.join("config.json"), "KEY=hidden\n")?;
    styr.id = styr.thread(&folder.to_string_lossy()).await?;
    let (_, config) = styr.open("config.json").await?;
    assert_eq!((&config["kind"], &config["path"], config.get("text")), (&json!("secret"), &json!("config.json"), None));
    Ok(())
}

/// Swaps two names in the project back and forth until told to stop.
#[cfg(target_os = "linux")]
fn swapping(
    project: &std::path::Path,
    one: &str,
    other: &str,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<()> {
    let (one, other, aside) = (project.join(one), project.join(other), project.join("aside"));
    std::thread::spawn(move || {
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            for (from, to) in [(&one, &aside), (&other, &one), (&one, &other), (&aside, &one)] {
                std::fs::rename(from, to).expect("a swap");
            }
        }
    })
}

/// Opening is an act of its own: it lets go of whoever waits at the other end of a pipe, and wakes some devices.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_pipe_outside_is_never_opened_even_when_swapped_in() -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let styr = Styr::start().await?;
    let pipe = styr.project.parent().context("a folder")?.join("pipe");
    ensure!(std::process::Command::new("mkfifo").arg(&pipe).status()?.success());
    styr.write("a.txt", "inside")?;
    std::os::unix::fs::symlink(&pipe, styr.project.join("link"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let swaps = swapping(&styr.project, "a.txt", "link", stop.clone());
    let (watched, done) = (pipe.clone(), stop.clone());
    // Without waiting, opening to write works only while someone has it open to read.
    let watch = std::thread::spawn(move || {
        let mut met = 0;
        while !done.load(Ordering::Relaxed) {
            met += usize::from(std::fs::File::options().write(true).custom_flags(0o4000).open(&watched).is_ok());
        }
        met
    });
    let since = std::time::Instant::now();
    while since.elapsed() < Duration::from_secs(8) {
        styr.open("a.txt").await?;
    }
    stop.store(true, Ordering::Relaxed);
    swaps.join().expect("the swaps");
    assert_eq!(watch.join().expect("the watch"), 0, "times the pipe outside was seen open");
    Ok(())
}

/// The size, the time and whether it is there are also something a file outside keeps to itself.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn nothing_is_told_about_a_file_outside_when_a_folder_is_swapped() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let styr = Styr::start().await?;
    let out = styr.project.parent().context("a folder")?.join("beside");
    std::fs::write(out.join("a"), "OUTSIDE, and longer")?;
    std::fs::write(styr.project.join("docs/a"), "inside")?;
    std::os::unix::fs::symlink(&out, styr.project.join("link"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let swaps = swapping(&styr.project, "docs", "link", stop.clone());
    let (mut sizes, mut exists, mut asked) = (0, 0, 0);
    let since = std::time::Instant::now();
    while since.elapsed() < Duration::from_secs(8) {
        asked += 1;
        let said: Value = styr.ask(&[("name", "docs/a"), ("facts", "true")]).await?.json().await?;
        sizes += usize::from(said["size"] == 19);
        // Only there outside.
        exists += styr.found(&["docs/secret.txt"]).await?.len();
    }
    stop.store(true, Ordering::Relaxed);
    swaps.join().expect("the swaps");
    assert_eq!((sizes, exists), (0, 0), "size and existence told, of {asked} each");
    Ok(())
}

/// A question about names stays cheap whatever a project holds, since a reply alone can cause it.
#[cfg(unix)]
#[tokio::test]
async fn names_through_many_links_do_not_keep_the_server_busy() -> Result<()> {
    let styr = Styr::start().await?;
    std::fs::create_dir(styr.project.join("d"))?;
    // macOS allows 1024 characters in a link.
    let turns = if cfg!(target_os = "macos") { 200 } else { 800 };
    // Each link goes in and out of a folder many times before it reaches the next.
    for i in 0..15 {
        std::os::unix::fs::symlink(format!("{}l{}", "d/../".repeat(turns), i + 1), styr.project.join(format!("l{i}")))?;
    }
    styr.write("l15", "end")?;
    let names: Vec<String> = (0..200).map(|i| format!("{}l0", "./".repeat(i))).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let since = std::time::Instant::now();
    let found = styr.found(&names).await?.len();
    let took = since.elapsed();
    assert!(took < Duration::from_secs(1), "{found} names took {took:?}");
    Ok(())
}
