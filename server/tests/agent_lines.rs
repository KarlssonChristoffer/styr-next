//! What an agent says is either understood or ends it with a reason, and all of it counts towards what it may leave unfinished.
//! The agent here is a small shell script, since each test says something of its own.
#![cfg(unix)]
use anyhow::{Context, Result};
use std::sync::Arc;
use std::time::Duration;
use styrd::model::{Body, Item};
use styrd::{store::Store, threads::Threads};

/// What the agent prints when it has read the first message. Then it only waits. Each test has a folder with its own.
const AGENT: &str = "#!/bin/sh
while read -r line; do case \"$line\" in *'\"type\":\"user\"'*) break;; esac; done
. ./says
while read -r line; do :; done
";

struct Styr {
    threads: Arc<Threads>,
    thread: String,
    _dir: tempfile::TempDir,
}

impl Styr {
    async fn start(says: &str) -> Result<Self> {
        static SET: std::sync::Once = std::sync::Once::new();
        let script = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("agent-lines-agent");
        SET.call_once(|| {
            let new = script.with_extension(std::process::id().to_string());
            std::fs::write(&new, AGENT).expect("a script");
            std::fs::set_permissions(&new, std::os::unix::fs::PermissionsExt::from_mode(0o700)).expect("a program");
            std::fs::rename(new, &script).expect("a whole script");
            // Every test uses the same value, set once.
            unsafe { std::env::set_var("STYR_CLAUDE", &script) };
        });
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("says"), says)?;
        let threads = Threads::new(Store::open(&dir.path().join("styr.db"))?)?;
        let cwd = dir.path().to_string_lossy().to_string();
        threads.trust(&cwd)?;
        let thread = threads.begin(&cwd, None, None, false, &uuid::Uuid::new_v4().to_string(), "hello", vec![]).await?;
        Ok(Self { threads, thread, _dir: dir })
    }

    /// The history once `ok` holds.
    async fn until(&self, ok: impl Fn(&[Item]) -> bool) -> Result<Vec<Item>> {
        for _ in 0..800 {
            let items = self.threads.read(&self.thread).await?.1;
            if ok(&items) {
                return Ok(items);
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        anyhow::bail!("not within 20 s")
    }
}

fn ended(items: &[Item]) -> Option<&str> {
    items.iter().find_map(|i| if let Body::Turn { error, .. } = &i.body { Some(error.as_deref().unwrap_or("")) } else { None })
}

fn asks(items: &[Item]) -> Vec<(&str, &str)> {
    let ask = |i| match i {
        &Item { body: Body::Ask { ref input, ref status, .. }, .. } => Some((input["command"].as_str().unwrap_or(""), status.as_str())),
        _ => None,
    };
    items.iter().filter_map(ask).collect()
}

/// Text cut in the middle of a character is JSON to the program that writes it. The agent waits for an answer, so the request is
/// shown. A yes sends back the command as it is shown.
#[tokio::test]
async fn a_request_with_half_a_character_is_shown() -> Result<()> {
    let says = r#"printf '%s\n' '{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo \ud83d \ud83e\uddea \\ud83d"}}}'"#;
    let styr = Styr::start(says).await?;
    let items = styr.until(|items| !asks(items).is_empty() || ended(items).is_some()).await.context("nobody was told")?;
    assert_eq!(asks(&items), [("echo \u{fffd} 🧪 \\ud83d", "open")]);
    styr.threads.shut_down().await;
    Ok(())
}

/// A tool whose output was cut the same way has ended, and is shown as such.
#[tokio::test]
async fn a_result_with_half_a_character_ends_its_tool() -> Result<()> {
    let says = r#"printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"ls"}}]}}' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"cut \uDDEA"}]}}'"#;
    let styr = Styr::start(says).await?;
    let done = |i: &Item| matches!(&i.body, Body::Tool { status, output, .. } if status == "ok" && output == "cut \u{fffd}");
    styr.until(|items| items.iter().any(done)).await?;
    styr.threads.shut_down().await;
    Ok(())
}

/// JSON that Styr cannot read at all may be a request too, so the agent does not go on waiting without a word.
#[tokio::test]
async fn json_that_cannot_be_read_ends_the_agent_with_a_reason() -> Result<()> {
    let says = r#"printf '%s\n' '{ not json' '{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"n":1e999}}}'"#;
    let styr = Styr::start(says).await?;
    let items = styr.until(|items| ended(items).is_some()).await?;
    assert!(ended(&items).is_some_and(|why| why.contains("could not read")), "{:?}", ended(&items));
    Ok(())
}

/// A program the agent runs can print a line that is a number, and one too large to read. That asks for nothing.
#[tokio::test]
async fn a_stray_number_is_ignored() -> Result<()> {
    let styr = Styr::start(r#"printf '%s\n' '1e999' '12345e678' '{"type":"result","subtype":"success"}'"#).await?;
    let items = styr.until(|items| ended(items).is_some()).await?;
    assert_eq!(ended(&items), Some(""));
    Ok(())
}

/// Every part of an open request stays in memory, so every part has to count.
#[tokio::test]
async fn every_part_of_an_open_request_counts() -> Result<()> {
    for part in [r#""decision_reason":"#, r#""tool_use_id":"#] {
        let says = format!(
            r#"long=$(head -c 4000000 /dev/zero | tr '\0' x)
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
printf '%s%s%s%s%s\n' '{{"type":"control_request","request_id":"' "$i" '","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"command":"ls"}},{part}"' "$long" '"}}}}'
done"#
        );
        let styr = Styr::start(&says).await?;
        let items = styr.until(|items| ended(items).is_some() || asks(items).len() == 12).await?;
        assert!(ended(&items).is_some_and(|why| why.contains("unfinished")), "{part} was not counted: {} open", asks(&items).len());
    }
    Ok(())
}
