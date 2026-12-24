//! Faults found in review of moving a conversation to and from a terminal. Each test fails until its fault is mended.
//! The whole program with a stand-in agent, on a loopback port, with a home folder of its own and made-up conversations.
#![cfg(unix)]
mod common;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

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

/// Five seconds from now, in the way Claude Code writes a time.
fn later() -> String {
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

/// A program in the place of `claude`. `{fake}` in the script is the usual stand-in.
fn stand_in(dir: &Path, script: &str) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("agent");
    std::fs::write(&path, script.replace("{fake}", env!("CARGO_BIN_EXE_fake_claude")))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(path)
}

/// A thread that has had one turn, and the id of its conversation.
async fn talked(styr: &Styr, project: &Path, text: &str) -> Result<(String, String)> {
    styr.trust(project).await?;
    let (status, new) = styr.post("/api/threads", json!({ "cwd": project, "text": text, "uuid": id() })).await?;
    ensure!(status == 200, "{new}");
    let thread = new["id"].as_str().context("id")?.to_string();
    let session = styr.rested(&thread).await?["session"].as_str().context("session")?.to_string();
    Ok((thread, session))
}

async fn say(styr: &Styr, thread: &str, text: &str) -> Result<(u16, Value)> {
    styr.post(&format!("/api/threads/{thread}/send"), json!({ "text": text, "uuid": id() })).await
}

/// The list hangs, so nobody knows whether the terminal has it. Other threads and the window must not wait for that.
#[tokio::test]
async fn a_list_that_hangs_holds_up_only_its_own_thread() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let agent = stand_in(dir.path(), "#!/bin/sh\n[ \"$1\" = agents ] && exec sleep 60\nexec '{fake}' \"$@\"\n")?;
    let styr = Styr::start_with(dir.path(), &agent).await?;
    let (thread, _) = talked(&styr, &project, "one").await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    let sending = say(&styr, &thread, "two");
    let looking = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let began = std::time::Instant::now();
        styr.threads().await.map(|_| began.elapsed())
    };
    let (sent, looked) = tokio::join!(sending, looking);
    let (_, took) = (sent?, looked?);
    assert!(took < Duration::from_secs(3), "the window had to wait {took:?} for its list of threads");
    Ok(())
}

/// The user copies the command, writes once more here and opens the terminal while that turn runs. The turn ends after what was said
/// there, and that is what the time of the thread hides.
#[tokio::test]
async fn words_from_a_terminal_during_a_turn_are_noticed_by_the_next_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    let (thread, session) = talked(&styr, &project, "one").await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    assert_eq!(say(&styr, &thread, "långsamt").await?.0, 200);
    // `later` is five seconds from now, and the turn goes on until after that.
    write(dir.path(), &project, &session, &entry("user", &project, &later(), "typed in the terminal"))?;
    styr.open_elsewhere(Some(&session))?;
    tokio::time::sleep(Duration::from_secs(7)).await;
    std::fs::write(project.join("go"), "")?;
    styr.rested(&thread).await?;
    let (status, answer) = say(&styr, &thread, "three").await?;
    assert_eq!(status, 400, "Styr went on beside an open terminal: {answer}");
    Ok(())
}

/// Typing here warms an agent. What the terminal then adds can end in something Styr does not know, and the command has been given.
#[tokio::test]
async fn an_agent_warmed_after_the_command_does_not_go_on_with_an_older_memory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    let (thread, session) = talked(&styr, &project, "one").await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    assert_eq!(styr.post(&format!("/api/threads/{thread}/warm"), json!({})).await?.0, 200);
    for _ in 0..200 {
        if styr.starts() == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(styr.starts(), 2, "one that knows the conversation as it was");
    // The user asks for something large to be read and closes the terminal before the answer.
    let large = json!([{ "type": "tool_result", "content": "x".repeat(1_200_000) }]);
    let result = json!({ "type": "user", "cwd": project, "timestamp": later(), "message": { "content": large } });
    let talk = entry("user", &project, &later(), "typed in the terminal") + &result.to_string() + "\n";
    write(dir.path(), &project, &session, &talk)?;
    assert_eq!(say(&styr, &thread, "two").await?.0, 200);
    styr.rested(&thread).await?;
    assert_eq!(styr.starts(), 3, "the agent from before the terminal went on without what was said there");
    Ok(())
}

/// Leaves a program running in the background, as when an agent has started a web server.
const LEAVES_SERVER: &str = r#"#!/bin/sh
[ "$1" = agents ] && exec '{fake}' "$@"
echo "0 start" >> "$FAKE_RECEIPTS"
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      uuid=$(printf '%s' "$line" | sed 's/.*"uuid":"\([^"]*\)".*/\1/')
      echo "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$uuid\",\"state\":\"started\"}"
      echo '{"type":"system","subtype":"init","session_id":"44444444-4444-4444-8444-444444444444"}'
      echo '{"type":"system","subtype":"task_started","task_id":"server","is_backgrounded":true}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"ok"}'
      echo "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$uuid\",\"state\":\"completed\"}" ;;
  esac
done
"#;

/// The refusal says to stop the agent first. That has to be possible.
#[tokio::test]
async fn a_thread_with_a_server_in_the_background_can_be_stopped_and_handed_over() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), LEAVES_SERVER)?).await?;
    let (thread, _) = talked(&styr, &project, "start the server").await?;
    let command = format!("/api/threads/{thread}/terminal");
    let (status, refused) = styr.post(&command, json!({})).await?;
    assert_eq!(status, 400, "{refused}");
    assert_eq!(styr.post(&format!("/api/threads/{thread}/background/stop"), json!({})).await?.0, 200);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let (status, refused) = styr.post(&command, json!({})).await?;
    assert_eq!(status, 200, "stopped as told, and still: {refused}");
    Ok(())
}

/// With something in the background Styr looks neither for new words nor for an open terminal.
#[tokio::test]
async fn a_background_server_does_not_hide_an_open_terminal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), LEAVES_SERVER)?).await?;
    let (thread, session) = talked(&styr, &project, "start the server").await?;
    write(dir.path(), &project, &session, &entry("user", &project, &later(), "typed in the terminal"))?;
    styr.open_elsewhere(Some(&session))?;
    let (status, answer) = say(&styr, &thread, "two").await?;
    assert_eq!(status, 400, "Styr went on beside an open terminal: {answer}");
    Ok(())
}

/// Claude Code restores the mode the conversation ended in, which is not the one the user has chosen here since.
#[tokio::test]
async fn plan_mode_chosen_at_rest_follows_to_the_terminal() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let mut styr = Styr::start(dir.path()).await?;
    let (thread, _) = talked(&styr, &project, "one").await?;
    // No agent runs after a restart, so nobody writes the choice into the conversation.
    styr.process.kill().await?;
    let styr = Styr::start(dir.path()).await?;
    let change = format!("http://127.0.0.1:{}/api/threads/{thread}", styr.port);
    let changed = styr.http.patch(change).bearer_auth(&styr.token).json(&json!({ "mode": "plan" })).send().await?;
    assert!(changed.status().is_success());
    assert_eq!(styr.thread(&thread).await?["mode"], "plan");
    let (_, given) = styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?;
    for one in given["commands"].as_array().context("commands")? {
        assert!(one["command"].to_string().contains("--permission-mode"), "the terminal can start with fewer questions: {one}");
    }
    Ok(())
}

/// Says that a terminal has the conversation, and has no answer the next time it is asked.
const OPEN_THEN_SILENT: &str = r#"#!/bin/sh
dir=${FAKE_AGENTS%/*}
if [ "$1" = agents ] && [ -e "$dir/unsteady" ]; then
  [ -e "$dir/asked" ] && exit 1
  : > "$dir/asked"
fi
exec '{fake}' "$@"
"#;

/// The first answer is about another process than Styr's own. That the second is missing does not close the terminal.
#[tokio::test]
async fn a_terminal_known_to_be_open_stays_open_when_the_next_answer_is_missing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), OPEN_THEN_SILENT)?).await?;
    let (thread, session) = talked(&styr, &project, "one").await?;
    assert_eq!(styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?.0, 200);
    assert_eq!(say(&styr, &thread, "two").await?.0, 200);
    styr.rested(&thread).await?;
    styr.open_elsewhere(Some(&session))?;
    std::fs::write(dir.path().join("unsteady"), "")?;
    let message = json!({ "text": "three", "uuid": id(), "closed": true });
    let (status, answer) = styr.post(&format!("/api/threads/{thread}/send"), message).await?;
    assert_eq!(status, 400, "the user's word overruled a terminal that was told as open: {answer}");
    Ok(())
}

/// The same without the mark, where nobody even said that it was closed.
#[tokio::test]
async fn new_words_and_an_open_terminal_are_not_forgotten_when_the_next_answer_is_missing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), OPEN_THEN_SILENT)?).await?;
    let (thread, session) = talked(&styr, &project, "one").await?;
    write(dir.path(), &project, &session, &entry("user", &project, &later(), "typed in the terminal"))?;
    styr.open_elsewhere(Some(&session))?;
    std::fs::write(dir.path().join("unsteady"), "")?;
    let (status, answer) = say(&styr, &thread, "two").await?;
    assert_eq!(status, 400, "Styr went on beside a terminal it had been told of: {answer}");
    Ok(())
}

/// Typing starts an agent, but it has said nothing, so the conversation still ends in the mode that was taken back.
#[tokio::test]
async fn a_mode_taken_back_is_not_restored_because_an_agent_was_warmed() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start(dir.path()).await?;
    styr.trust(&project).await?;
    let first = json!({ "cwd": project, "text": "one", "uuid": id(), "mode": "acceptEdits" });
    let (_, new) = styr.post("/api/threads", first).await?;
    let thread = new["id"].as_str().context("id")?;
    styr.rested(thread).await?;
    let change = format!("http://127.0.0.1:{}/api/threads/{thread}", styr.port);
    let changed = styr.http.patch(change).bearer_auth(&styr.token).json(&json!({ "mode": null })).send().await?;
    assert!(changed.status().is_success());
    assert_eq!(styr.post(&format!("/api/threads/{thread}/warm"), json!({})).await?.0, 200);
    let (_, given) = styr.post(&format!("/api/threads/{thread}/terminal"), json!({})).await?;
    for one in given["commands"].as_array().context("commands")? {
        assert!(one["command"].to_string().contains("--permission-mode"), "the terminal can go back to accepting edits: {one}");
    }
    Ok(())
}

/// Has read the first message and left something running. The second is in its input for a while before it begins with that.
const GAP: &str = r#"#!/bin/sh
[ "$1" = agents ] && exec '{fake}' "$@"
n=0
while IFS= read -r line; do
  case "$line" in *'"type":"user"'*) ;; *) continue ;; esac
  n=$((n + 1))
  uuid=$(printf '%s' "$line" | sed 's/.*"uuid":"\([^"]*\)".*/\1/')
  echo "$$" >>'{dir}/readers'
  echo "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$uuid\",\"state\":\"started\"}"
  echo '{"type":"system","subtype":"init","session_id":"44444444-4444-4444-8444-444444444444"}'
  if [ $n = 1 ]; then
    echo '{"type":"system","subtype":"task_started","task_id":"server","is_backgrounded":true}'
    while [ ! -e '{dir}/end' ]; do sleep 0.05; done
  fi
  echo '{"type":"result","subtype":"success","is_error":false,"result":"ok"}'
  echo "{\"type\":\"command_lifecycle\",\"command_uuid\":\"$uuid\",\"state\":\"completed\"}"
  [ $n != 1 ] || while [ ! -e '{dir}/next' ]; do sleep 0.05; done
done
"#;

#[tokio::test]
async fn a_stop_between_two_turns_never_lets_go_of_an_agent_with_a_message() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let project = dir.path().join("project");
    std::fs::create_dir(&project)?;
    let styr = Styr::start_with(dir.path(), &stand_in(dir.path(), &GAP.replace("{dir}", &dir.path().display().to_string()))?).await?;
    styr.trust(&project).await?;
    let (_, new) = styr.post("/api/threads", json!({ "cwd": project, "text": "one", "uuid": id() })).await?;
    let thread = new["id"].as_str().context("id")?.to_string();
    let readers = || std::fs::read_to_string(dir.path().join("readers")).unwrap_or_default();
    for _ in 0..200 {
        if !readers().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(say(&styr, &thread, "two").await?.0, 200);
    std::fs::write(dir.path().join("end"), "")?;
    for _ in 0..200 {
        let items = styr.get(&format!("/api/threads/{thread}")).await?.1["items"].clone();
        if items.as_array().context("items")?.iter().any(|i| i["kind"] == "turn") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // Meant for the turn that has just ended.
    assert_eq!(styr.post(&format!("/api/threads/{thread}/stop"), json!({ "read": true })).await?.0, 200);
    assert_eq!(styr.thread(&thread).await?["background"], true, "a stop ended something else than the turn");
    let (status, why) = styr.post(&format!("/api/threads/{thread}/background/stop"), json!({})).await?;
    assert_eq!(status, 400, "{why}");
    std::fs::write(dir.path().join("next"), "")?;
    assert_eq!(say(&styr, &thread, "three").await?.0, 200);
    for _ in 0..200 {
        if readers().lines().count() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let all = readers();
    assert_eq!(all.lines().count(), 3, "a message was lost");
    assert_eq!(all.lines().collect::<std::collections::HashSet<_>>().len(), 1, "two agents had the conversation");
    Ok(())
}
