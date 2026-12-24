//! A conversation that moves between a terminal and Styr. The whole program with a fake agent, on a loopback port and with a
//! home folder of its own. Every conversation here is made up.
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const SECOND: &str = "22222222-2222-4222-8222-222222222222";
const THIRD: &str = "33333333-3333-4333-8333-333333333333";

struct Styr {
    process: tokio::process::Child,
    http: reqwest::Client,
    port: u16,
    token: String,
    home: PathBuf,
}

/// The folder Claude Code keeps a project's conversations in, by its documented rule.
fn kept(home: &Path, project: &Path) -> PathBuf {
    let real = project.canonicalize().expect("a project");
    let real = real.to_str().expect("text").trim_start_matches(r"\\?\");
    let name: String = real.encode_utf16().map(|c| char::from_u32(c.into()).filter(char::is_ascii_alphanumeric).unwrap_or('-')).collect();
    home.join(".claude").join("projects").join(name)
}

fn entry(kind: &str, project: &Path, at: &str, text: &str) -> String {
    let real = project.canonicalize().expect("a project");
    let cwd = real.to_str().expect("text").trim_start_matches(r"\\?\");
    json!({ "type": kind, "cwd": cwd, "entrypoint": "cli", "timestamp": at, "message": { "role": kind, "content": text } }).to_string()
        + "\n"
}

fn write(home: &Path, project: &Path, id: &str, text: &str) -> Result<PathBuf> {
    let folder = kept(home, project);
    std::fs::create_dir_all(&folder)?;
    let file = folder.join(format!("{id}.jsonl"));
    std::fs::write(&file, text)?;
    Ok(file)
}

impl Styr {
    async fn start(dir: &Path) -> Result<Self> {
        Self::start_with(dir, Path::new(env!("CARGO_BIN_EXE_fake_claude"))).await
    }

    async fn start_with(dir: &Path, agent: &Path) -> Result<Self> {
        let home = dir.join("home");
        std::fs::remove_file(home.join("port")).ok();
        let process = common::styrd()
            .env("STYR_HOME", &home)
            .env("HOME", dir)
            .env("USERPROFILE", dir)
            .env("STYR_PORT", "0")
            .env("STYR_CLAUDE", agent)
            .env("FAKE_RECEIPTS", dir.join("receipts"))
            .env("FAKE_AGENTS", dir.join("agents.json"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CLAUDE_CODE_PROJECT_DIR_NAME")
            .env_remove("STYR_DEV_ORIGIN")
            .spawn()?;
        let port = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if let Some(port) = std::fs::read_to_string(home.join("port")).ok().and_then(|p| p.parse().ok()) {
                    return port;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await?;
        let token = std::fs::read_to_string(home.join("token"))?;
        Ok(Self { process, http: reqwest::Client::builder().no_proxy().build()?, port, token, home: dir.into() })
    }

    async fn post(&self, path: &str, body: Value) -> Result<(u16, Value)> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.post(to).bearer_auth(&self.token).json(&body).send().await?;
        Ok((answer.status().as_u16(), answer.json().await.unwrap_or_default()))
    }

    async fn get(&self, path: &str) -> Result<(u16, Value)> {
        let to = format!("http://127.0.0.1:{}{path}", self.port);
        let answer = self.http.get(to).bearer_auth(&self.token).send().await?;
        Ok((answer.status().as_u16(), answer.json().await.unwrap_or_default()))
    }

    async fn trust(&self, folder: &Path) -> Result<()> {
        ensure!(self.post("/api/trust", json!({ "cwd": folder })).await?.0 == 200);
        Ok(())
    }

    async fn earlier(&self, folder: &Path) -> Result<(u16, Value)> {
        let to = format!("http://127.0.0.1:{}/api/conversations", self.port);
        let folder = [("cwd", folder.to_str().context("text")?)];
        let answer = self.http.get(to).query(&folder).bearer_auth(&self.token).send().await?;
        Ok((answer.status().as_u16(), answer.json().await.unwrap_or_default()))
    }

    async fn carry_on(&self, folder: &Path, conversation: &str, text: &str) -> Result<(u16, Value)> {
        self.post("/api/conversations", json!({ "cwd": folder, "conversation": conversation, "text": text, "uuid": id() })).await
    }

    async fn threads(&self) -> Result<Vec<Value>> {
        Ok(self.get("/api/state").await?.1["threads"].as_array().context("threads")?.clone())
    }

    async fn thread(&self, id: &str) -> Result<Value> {
        self.threads().await?.into_iter().find(|t| t["id"] == id).context("the thread")
    }

    async fn rested(&self, id: &str) -> Result<Value> {
        for _ in 0..600 {
            let thread = self.thread(id).await?;
            if thread["state"] != "working" && thread["activity"].is_null() {
                return Ok(thread);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        anyhow::bail!("still at work")
    }

    async fn items(&self, id: &str) -> Result<Vec<Value>> {
        Ok(self.get(&format!("/api/threads/{id}")).await?.1["items"].as_array().context("items")?.clone())
    }

    fn starts(&self) -> usize {
        std::fs::read_to_string(self.home.join("receipts")).unwrap_or_default().lines().filter(|l| l.ends_with(" start")).count()
    }

    fn open_elsewhere(&self, conversation: Option<&str>) -> Result<()> {
        let open = conversation.map(|id| json!({ "pid": 1, "kind": "interactive", "status": "idle", "sessionId": id }));
        Ok(std::fs::write(self.home.join("agents.json"), json!(open.into_iter().collect::<Vec<_>>()).to_string())?)
    }
}

fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn notes(items: &[Value]) -> Vec<&str> {
    items.iter().filter(|i| i["kind"] == "note").filter_map(|i| i["text"].as_str()).collect()
}

/// A time in the way Claude Code writes it, far later than any test runs.
fn later(home: &Path) -> String {
    // The clock of this computer, as a file system tells it, and one hour of margin is not needed: only the order counts.
    let _ = home;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("a clock").as_secs() + 5;
    let (days, rest) = (now / 86_400, now % 86_400);
    // Years since 1970, by counting: tests need no calendar library.
    let (mut year, mut left) = (1970, days);
    let long = |y: u64| y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    while left >= if long(year) { 366 } else { 365 } {
        left -= if long(year) { 366 } else { 365 };
        year += 1;
    }
    let mut month = 0;
    let lengths = [31, if long(year) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    while left >= lengths[month] {
        left -= lengths[month];
        month += 1;
    }
    format!("{year}-{:02}-{:02}T{:02}:{:02}:{:02}.000Z", month + 1, left + 1, rest / 3600, rest / 60 % 60, rest % 60)
}

#[tokio::test]
async fn earlier_conversations_are_told_only_for_an_approved_folder() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("Åsa's projekt");
    // The documented rule writes both of these folders the same way.
    let twin = dir.path().join("Åsa-s-projekt");
    std::fs::create_dir(&project)?;
    std::fs::create_dir(&twin)?;
    assert_eq!(kept(dir.path(), &project), kept(dir.path(), &twin));
    write(dir.path(), &project, FIRST, &entry("user", &project, "2026-01-02T03:04:05.000Z", "Fix the \"Pay\" button, är du snäll"))?;
    write(dir.path(), &twin, SECOND, &entry("user", &twin, "2026-01-02T03:04:05.000Z", "A secret of the other folder"))?;
    let styr = Styr::start(dir.path()).await?;
    let (status, refused) = styr.earlier(&project).await?;
    assert_eq!(status, 400, "nobody said yes to this folder: {refused}");
    assert!(!refused.to_string().contains("Pay"));
    styr.trust(&project).await?;
    let (status, told) = styr.earlier(&project).await?;
    assert_eq!(status, 200, "{told}");
    assert_eq!(told["conversations"].as_array().map(Vec::len), Some(1), "{told}");
    let one = &told["conversations"][0];
    assert_eq!((one["id"].as_str(), one["words"].as_str()), (Some(FIRST), Some("Fix the \"Pay\" button, är du snäll")));
    assert_eq!(one["started"], 1_767_323_045_000_i64);
    // The other folder's conversation gives no way in, and choosing it approves nothing.
    let (status, refused) = styr.carry_on(&project, SECOND, "go on").await?;
    assert_eq!(status, 400, "{refused}");
    let (status, refused) = styr.carry_on(&twin, SECOND, "go on").await?;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(styr.get("/api/trust?cwd=%2F").await?.1["trusted"], false);
    assert!(styr.threads().await?.is_empty());
    assert_eq!(styr.starts(), 0);
    Ok(())
}

#[tokio::test]
async fn a_terminal_conversation_goes_on_in_one_thread_only() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let said = "Words only the terminal has";
    write(dir.path(), &project, FIRST, &entry("user", &project, "2026-01-02T03:04:05.000Z", said))?;
    let styr = Styr::start(dir.path()).await?;
    styr.trust(&project).await?;
    // One started ahead has no memory of it and must not be used.
    assert_eq!(styr.post("/api/prepare", json!({ "cwd": project })).await?.0, 200);
    let message = json!({ "cwd": project, "conversation": FIRST, "text": "go on", "uuid": id() });
    let (status, new) = styr.post("/api/conversations", message.clone()).await?;
    assert_eq!(status, 200, "{new}");
    let thread = new["id"].as_str().context("id")?;
    let about = styr.rested(thread).await?;
    assert_eq!(about["session"], FIRST, "the agent resumed it");
    assert_eq!(about["mode"], Value::Null);
    let items = styr.items(thread).await?;
    assert_eq!(items[0]["kind"], "note", "{items:?}");
    assert!(items[0]["text"].as_str().context("text")?.contains("not shown here"));
    assert_eq!(items[1]["text"], "go on");
    // A lost answer is asked for again, and gives the same thread.
    assert_eq!(styr.post("/api/conversations", message).await?.1["id"], thread);
    let (status, refused) = styr.carry_on(&project, FIRST, "once more").await?;
    assert_eq!(status, 400);
    assert!(refused["error"].as_str().context("error")?.contains("already in Styr"), "{refused}");
    assert_eq!(styr.earlier(&project).await?.1["conversations"][0]["thread"], thread);
    assert_eq!(styr.threads().await?.len(), 1);
    // Nothing of what was said there is in Styr's own files.
    for file in std::fs::read_dir(dir.path().join("home"))? {
        let bytes = std::fs::read(file?.path()).unwrap_or_default();
        assert!(!bytes.windows(said.len()).any(|w| w == said.as_bytes()));
    }
    Ok(())
}

#[tokio::test]
async fn what_cannot_be_carried_on_starts_nothing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    write(dir.path(), &project, FIRST, &entry("user", &project, "2026-01-02T03:04:05.000Z", "hello"))?;
    let styr = Styr::start(dir.path()).await?;
    styr.trust(&project).await?;
    for (what, change) in [
        ("gone", json!({ "conversation": THIRD })),
        ("no id", json!({ "conversation": "../../secret" })),
        ("a flag", json!({ "conversation": "--dangerously-skip-permissions" })),
        ("a copy", json!({ "copy": true })),
        ("a mode that skips every question", json!({ "mode": "bypassPermissions" })),
        ("another computer", json!({ "cwd": "ssh://box/tmp/project" })),
    ] {
        let mut message = json!({ "cwd": project, "conversation": FIRST, "text": "go on", "uuid": id() });
        for (key, value) in change.as_object().context("a change")? {
            message[key] = value.clone();
        }
        let (status, answer) = styr.post("/api/conversations", message).await?;
        assert_eq!(status, 400, "{what}: {answer}");
    }
    styr.open_elsewhere(Some(FIRST))?;
    let (status, answer) = styr.carry_on(&project, FIRST, "go on").await?;
    assert_eq!(status, 400);
    assert!(answer["error"].as_str().context("error")?.contains("open in a terminal"), "{answer}");
    assert!(styr.threads().await?.is_empty());
    assert_eq!(styr.starts(), 0);
    styr.open_elsewhere(None)?;
    assert_eq!(styr.carry_on(&project, FIRST, "go on").await?.0, 200);
    Ok(())
}

#[tokio::test]
async fn a_thread_goes_to_the_terminal_and_comes_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let mut styr = Styr::start(dir.path()).await?;
    styr.trust(&project).await?;
    let (_, new) = styr.post("/api/threads", json!({ "cwd": project, "text": "långsamt", "uuid": id() })).await?;
    let thread = new["id"].as_str().context("id")?.to_string();
    let command = format!("/api/threads/{thread}/terminal");
    let (status, busy) = styr.post(&command, json!({})).await?;
    assert_eq!(status, 400, "the agent is at work: {busy}");
    std::fs::write(project.join("go"), "")?;
    let session = styr.rested(&thread).await?["session"].as_str().context("session")?.to_string();
    let (status, given) = styr.post(&command, json!({})).await?;
    assert_eq!(status, 200, "{given}");
    let commands = given["commands"].as_array().context("commands")?;
    assert_eq!(commands.len(), 2);
    assert!(commands.iter().all(|c| c["command"].as_str().is_some_and(|c| c.contains(&session) && c.contains("claude --resume"))));
    assert_eq!(styr.starts(), 1);

    // It is open there. The user's words stay in the window, since nothing took them.
    styr.open_elsewhere(Some(&session))?;
    let message = json!({ "text": "hello again", "uuid": id() });
    let (status, refused) = styr.post(&format!("/api/threads/{thread}/send"), message.clone()).await?;
    assert_eq!(status, 400);
    assert!(refused["error"].as_str().context("error")?.contains("open in a terminal"), "{refused}");
    assert_eq!(styr.starts(), 1, "nothing was started beside the terminal");
    assert_eq!(styr.thread(&thread).await?["unsent"], 0);

    // Closed again, with more in it.
    write(dir.path(), &project, &session, &entry("assistant", &project, &later(dir.path()), "Said in the terminal"))?;
    styr.open_elsewhere(None)?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/send"), message.clone()).await?.0, 200);
    styr.rested(&thread).await?;
    let items = styr.items(&thread).await?;
    assert_eq!(notes(&items).len(), 1, "{items:?}");
    assert!(notes(&items)[0].contains("not shown here") && !items.iter().any(|i| i.to_string().contains("Said in the terminal")));
    assert_eq!(styr.starts(), 2, "a new agent read all of it");
    // Told once, also after a restart, and an ordinary message keeps its agent.
    assert_eq!(styr.post(&format!("/api/threads/{thread}/send"), message).await?.0, 200, "the same message again");
    styr.process.kill().await?;
    let styr = Styr::start(dir.path()).await?;
    assert_eq!(notes(&styr.items(&thread).await?).len(), 1);
    Ok(())
}

/// The command can be used again long after it was copied, while Styr's agent rests with an older memory of the talk.
#[tokio::test]
async fn a_resting_agent_never_goes_on_without_what_was_said_elsewhere() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    styr.trust(&project).await?;
    let (_, new) = styr.post("/api/threads", json!({ "cwd": project, "text": "one", "uuid": id() })).await?;
    let thread = new["id"].as_str().context("id")?;
    let session = styr.rested(thread).await?["session"].as_str().context("session")?.to_string();
    let send = format!("/api/threads/{thread}/send");
    // What its own agent wrote is older than the end of the turn, and other kinds of entries say nothing.
    let mut talk = entry("user", &project, "2026-01-02T03:04:05.000Z", "one") + "{ damaged\n\n[]\n";
    talk += &entry("some-new-kind", &project, &later(dir.path()), "x");
    talk += &entry("user", &project, &later(dir.path()), "<command-name>/exit</command-name>");
    write(dir.path(), &project, &session, &talk)?;
    assert_eq!(styr.post(&send, json!({ "text": "two", "uuid": id() })).await?.0, 200);
    styr.rested(thread).await?;
    assert_eq!((styr.starts(), notes(&styr.items(thread).await?).len()), (1, 0));
    talk += &entry("user", &project, &later(dir.path()), "typed in the terminal");
    write(dir.path(), &project, &session, &talk)?;
    assert_eq!(styr.post(&send, json!({ "text": "three", "uuid": id() })).await?.0, 200);
    styr.rested(thread).await?;
    assert_eq!((styr.starts(), notes(&styr.items(thread).await?).len()), (2, 1));
    Ok(())
}

/// A program in the place of `claude`. `{fake}` in the script is the usual stand-in, and `{dir}` the test's folder.
#[cfg(unix)]
fn stand_in(dir: &Path, script: &str) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("agent");
    let script = script.replace("{fake}", env!("CARGO_BIN_EXE_fake_claude")).replace("{dir}", &dir.display().to_string());
    std::fs::write(&path, script)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

/// A thread that has had one turn, and the id of its conversation.
#[cfg(unix)]
async fn talked(styr: &Styr, project: &Path) -> Result<(String, String)> {
    styr.trust(project).await?;
    let (status, new) = styr.post("/api/threads", json!({ "cwd": project, "text": "one", "uuid": id() })).await?;
    anyhow::ensure!(status == 200, "{new}");
    let thread = new["id"].as_str().context("id")?.to_string();
    let session = styr.rested(&thread).await?["session"].as_str().context("session")?.to_string();
    Ok((thread, session))
}

#[cfg(unix)]
#[tokio::test]
async fn when_nobody_can_tell_the_user_decides() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    // An older Claude Code has no such list.
    let agent = stand_in(dir.path(), "#!/bin/sh\n[ \"$1\" = agents ] && exit 1\nexec '{fake}' \"$@\"\n")?;
    let styr = Styr::start_with(dir.path(), &agent).await?;
    let (thread, _) = talked(&styr, &project).await?;
    let send = format!("/api/threads/{thread}/send");
    // Without the command nothing points to a terminal.
    assert_eq!(styr.post(&send, json!({ "text": "two", "uuid": id() })).await?.0, 200);
    styr.rested(&thread).await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    let mut message = json!({ "text": "three", "uuid": id() });
    let (status, refused) = styr.post(&send, message.clone()).await?;
    assert_eq!((status, refused["unchecked"].as_str()), (400, Some("terminal")), "{refused}");
    assert!(refused["error"].as_str().context("error")?.contains("could not check"));
    assert_eq!((styr.starts(), styr.thread(&thread).await?["unsent"].as_i64()), (1, Some(0)), "nothing was taken or started");
    message["closed"] = json!(true);
    assert_eq!(styr.post(&send, message).await?.0, 200);
    styr.rested(&thread).await?;
    assert_eq!(styr.starts(), 2);
    Ok(())
}

#[cfg(unix)]
#[tokio::test]
async fn a_yes_does_not_overrule_a_terminal_that_is_open() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    let (thread, session) = talked(&styr, &project).await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    styr.open_elsewhere(Some(&session.to_uppercase()))?;
    let (status, refused) =
        styr.post(&format!("/api/threads/{thread}/send"), json!({ "text": "two", "uuid": id(), "closed": true })).await?;
    assert_eq!((status, refused["unchecked"].as_str()), (400, None), "{refused}");
    Ok(())
}

/// Takes a while to end after its input has closed, and is in the list of Claude Codes until then, as another process.
#[cfg(unix)]
const SLOW_END: &str = r#"#!/bin/sh
if [ "$1" = agents ]; then
  [ -e '{dir}/here' ] && printf '[{"pid":1,"sessionId":"%s"}]' "$(cat '{dir}/session')" || echo '[]'
  exit
fi
[ -e '{dir}/here' ] && touch '{dir}/two'
touch '{dir}/here'
'{fake}' "$@"
sleep "$(cat '{dir}/slow')"
rm '{dir}/here'
"#;

#[cfg(unix)]
#[tokio::test]
async fn the_command_comes_when_the_agent_here_has_ended() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    std::fs::write(dir.path().join("slow"), "1")?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), SLOW_END)?).await?;
    let (thread, session) = talked(&styr, &project).await?;
    std::fs::write(dir.path().join("session"), &session)?;
    let here = dir.path().join("here");
    assert!(here.exists());
    let command = format!("/api/threads/{thread}/terminal");
    assert_eq!(styr.post(&command, json!({})).await?.0, 200);
    assert!(!here.exists(), "two could have written at once");
    // Styr's own agent is never taken for a terminal, whatever number it has.
    assert_eq!(styr.post(&format!("/api/threads/{thread}/warm"), json!({})).await?.0, 200);
    for _ in 0..200 {
        if here.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(here.exists());
    let (status, answer) = styr.post(&format!("/api/threads/{thread}/send"), json!({ "text": "two", "uuid": id() })).await?;
    assert_eq!(status, 200, "{answer}");
    styr.rested(&thread).await?;
    // One that does not end by itself is ended.
    std::fs::write(dir.path().join("slow"), "60")?;
    let (status, answer) = styr.post(&command, json!({})).await?;
    assert_eq!(status, 200, "{answer}");
    Ok(())
}

/// Stop lets the agent end what it started, and the next message can come before that is done.
#[cfg(unix)]
#[tokio::test]
async fn a_message_after_stopping_background_work_waits_for_the_agent_to_end() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    std::fs::write(dir.path().join("slow"), "1")?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), SLOW_END)?).await?;
    let (thread, _) = talked(&styr, &project).await?;
    let send = format!("/api/threads/{thread}/send");
    assert_eq!(styr.post(&send, json!({ "text": "bakgrund", "uuid": id() })).await?.0, 200);
    assert_eq!(styr.rested(&thread).await?["background"], true);
    assert_eq!(styr.post(&format!("/api/threads/{thread}/background/stop"), json!({})).await?.0, 200);
    let (status, answer) = styr.post(&send, json!({ "text": "two", "uuid": id() })).await?;
    assert_eq!(status, 200, "{answer}");
    styr.rested(&thread).await?;
    assert_eq!(styr.starts(), 2);
    assert!(!dir.path().join("two").exists(), "two agents had the conversation at once");
    Ok(())
}

/// Each message is checked in turn, and the slow one must not be overtaken.
#[cfg(unix)]
#[tokio::test]
async fn messages_keep_their_order_while_styr_looks() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let agent = stand_in(dir.path(), "#!/bin/sh\n[ \"$1\" = agents ] && sleep 1\nexec '{fake}' \"$@\"\n")?;
    let styr = Styr::start_with(dir.path(), &agent).await?;
    let (thread, _) = talked(&styr, &project).await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    let send = format!("/api/threads/{thread}/send");
    let after = |ms, text| {
        let (styr, send) = (&styr, &send);
        async move {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            styr.post(send, json!({ "text": text, "uuid": id() })).await
        }
    };
    let (a, b) = tokio::join!(after(0, "first"), after(200, "second"));
    assert_eq!((a?.0, b?.0), (200, 200));
    styr.rested(&thread).await?;
    let items = styr.items(&thread).await?;
    let said: Vec<_> = items.iter().filter(|i| i["kind"] == "user").filter_map(|i| i["text"].as_str()).collect();
    assert_eq!(said, ["one", "first", "second"]);
    Ok(())
}

/// Once all that was said since is known to come from here, the thread is an ordinary one again.
#[cfg(unix)]
#[tokio::test]
async fn the_mark_goes_only_when_the_agent_is_known_to_have_it_all() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    let (thread, session) = talked(&styr, &project).await?;
    let send = async |text: &str| -> Result<Value> {
        let (status, answer) = styr.post(&format!("/api/threads/{thread}/send"), json!({ "text": text, "uuid": id() })).await?;
        anyhow::ensure!(status == 200, "{answer}");
        styr.rested(&thread).await
    };
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    let old = "2026-01-02T03:04:05.000Z";
    // Nothing says who wrote this, so it proves nothing.
    write(dir.path(), &project, &session, &entry("user", &project, old, "one").replace("\"cli\"", "null"))?;
    assert_eq!((send("two").await?["terminal"].as_bool(), styr.starts()), (Some(true), 2));
    assert_eq!((send("three").await?["terminal"].as_bool(), styr.starts()), (Some(true), 3), "each one reads it again");
    write(dir.path(), &project, &session, &entry("user", &project, old, "one").replace("\"cli\"", "\"sdk-cli\""))?;
    assert_eq!((send("four").await?["terminal"].as_bool(), styr.starts()), (None, 3), "the agent has it all");
    // Asked for the command again, the first message after it is as careful as before.
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    assert_eq!((send("five").await?["terminal"].as_bool(), styr.starts()), (Some(true), 4));
    Ok(())
}

/// The terminal's words are older than the end of the turn, but say that no program wrote them.
#[cfg(unix)]
#[tokio::test]
async fn words_typed_during_a_turn_are_told_also_without_the_command() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    let (thread, session) = talked(&styr, &project).await?;
    let send = format!("/api/threads/{thread}/send");
    assert_eq!(styr.post(&send, json!({ "text": "långsamt", "uuid": id() })).await?.0, 200);
    let at = later(dir.path());
    let ours = entry("user", &project, "2026-01-02T03:04:05.000Z", "one").replace("\"cli\"", "\"sdk-cli\"");
    write(dir.path(), &project, &session, &(ours + &entry("user", &project, &at, "typed in the terminal")))?;
    tokio::time::sleep(Duration::from_secs(6)).await;
    std::fs::write(project.join("go"), "")?;
    styr.rested(&thread).await?;
    for text in ["three", "four"] {
        assert_eq!(styr.post(&send, json!({ "text": text, "uuid": id() })).await?.0, 200);
        styr.rested(&thread).await?;
    }
    let items = styr.items(&thread).await?;
    assert_eq!((notes(&items).len(), styr.starts()), (1, 2), "told once: {items:?}");
    assert!(notes(&items)[0].contains("may not have all of it"));
    Ok(())
}

/// Two files whose names differ only in the size of the letters are one conversation to many disks.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn large_and_small_letters_give_one_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let small = "abcdefab-1111-4111-8111-111111111111";
    for id in [small, &small.to_uppercase()] {
        write(dir.path(), &project, id, &entry("user", &project, "2026-01-02T03:04:05.000Z", "hello"))?;
    }
    let styr = Styr::start(dir.path()).await?;
    styr.trust(&project).await?;
    let told = styr.earlier(&project).await?.1;
    assert_eq!(told["conversations"].as_array().map(Vec::len), Some(1), "{told}");
    let (status, new) = styr.carry_on(&project, small, "go on").await?;
    assert_eq!(status, 200, "{new}");
    let (status, refused) = styr.carry_on(&project, &small.to_uppercase(), "go on").await?;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(styr.earlier(&project).await?.1["conversations"][0]["thread"], new["id"]);
    Ok(())
}
