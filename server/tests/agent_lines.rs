//! What an agent says is either understood or ends it with a reason, and all of it counts towards what it may leave unfinished.
//! The agent here is a small shell script, since each test says something of its own. Alone in its file: it sets `STYR_CLAUDE`.
#![cfg(unix)]
use anyhow::Result;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use styrd::{model::Body, store::Store, threads::Threads};

/// An agent that answers the first message with what `says` prints, and then only waits.
async fn agent(dir: &Path, says: &str) -> Result<(Arc<Threads>, String)> {
    use std::os::unix::fs::PermissionsExt;
    let script = dir.join("agent");
    let text = format!(
        "#!/bin/sh\nwhile read -r line; do case \"$line\" in *'\"type\":\"user\"'*) break;; esac; done\n{says}\nwhile read -r line; do :; done\n"
    );
    std::fs::write(&script, text)?;
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))?;
    // One test, so that nothing else reads this meanwhile.
    unsafe { std::env::set_var("STYR_CLAUDE", &script) };
    let hub = Threads::new(Store::open(&dir.join("styr.db"))?)?;
    let cwd = dir.to_string_lossy().to_string();
    hub.trust(&cwd)?;
    let thread = hub.begin(&cwd, None, None, false, &uuid::Uuid::new_v4().to_string(), "hello", vec![]).await?;
    Ok((hub, thread))
}

/// How many requests are shown, and whether the turn has ended.
async fn shown(hub: &Threads, thread: &str) -> Result<(usize, bool)> {
    let items = hub.read(thread).await?.1;
    let asks = items.iter().filter(|i| matches!(i.body, Body::Ask { .. })).count();
    Ok((asks, items.iter().any(|i| matches!(i.body, Body::Turn { .. }))))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_the_agent_waits_for_is_lost_and_everything_open_counts() -> Result<()> {
    // Text cut in the middle of a character is still JSON to the program that writes it. If Styr cannot read the request it
    // has to say so. Otherwise the agent waits for ever for an answer to something the user never saw.
    let dir = tempfile::tempdir()?;
    let says = r#"printf '%s\n' '{"type":"control_request","request_id":"a","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo \ud83d"}}}'"#;
    let (hub, thread) = agent(dir.path(), says).await?;
    let mut known = false;
    for _ in 0..120 {
        let (asks, ended) = shown(&hub, &thread).await?;
        known = asks > 0 || ended;
        if known {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    hub.shut_down().await;

    // Every part of an open request stays in memory, so every part has to count.
    let dir = tempfile::tempdir()?;
    let says = r#"long=$(head -c 4000000 /dev/zero | tr '\0' x)
for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
printf '%s%s%s%s%s\n' '{"type":"control_request","request_id":"' "$i" '","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"},"decision_reason":"' "$long" '"}}'
done"#;
    let (hub, thread) = agent(dir.path(), says).await?;
    let (mut asks, mut ended) = (0, false);
    for _ in 0..400 {
        (asks, ended) = shown(&hub, &thread).await?;
        if ended || asks == 12 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    hub.shut_down().await;
    let mut missed = vec![];
    if !known {
        missed.push("a request that could not be read left the agent waiting and nobody was told");
    }
    if !ended {
        missed.push("a part of the open requests was not counted");
    }
    assert!(missed.is_empty(), "{missed:?} ({asks} open)");
    Ok(())
}
