#!/usr/bin/env bash
# bash tests/sqlite-upgrade.test.sh (Linux, full history and cached crates).
# No listener. Drafts and pending browser receipts are outside SQLite.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
new=$(git rev-parse --verify HEAD)
export CARGO_PROFILE_TEST_DEBUG=0
scratch=$(mktemp -d /tmp/hub-styr-upgrade-XXXXXXXX)
trap 'rm -rf -- "$scratch"' EXIT
export FAKE_PACE=1

cat > "$scratch/upgrade.rs" <<'RUST'
//! Compile against each revision's own server and fake agent.
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{env, fs, path::PathBuf, time::Duration};
use styrd::{model::{Body, Image, Item, State}, store::Store, threads::Threads};

const SENDING: &str = "Missing receipt";
const QUEUED: &str = "Interrupted queue";
const FIRST: &str = "Snapshot Åäö\nSecond line 🐾";
const NEXT: &str = "Follow-up";
const FAILURE: &str = "fel"; // Old fake agent's failure trigger.

fn pictures() -> Vec<Image> {
    [0, 255].into_iter().map(|red| {
        let mut bytes = b"GIF89a\x01\0\x01\0\x80\0\0".to_vec();
        bytes.extend([red, 0, 0, 255, 255, 255]);
        bytes.extend(b",\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;");
        Image { media: "image/gif".into(), bytes }
    }).collect()
}

async fn seed(hub: &std::sync::Arc<Threads>, cwd: &str) -> Result<()> {
    hub.trust(cwd)?;
    for (archive, prompts) in [(true, vec![FIRST, NEXT]), (false, vec![FAILURE])] {
        let thread = hub.create(cwd, None, None, false, prompts[0]).await?;
        for prompt in prompts {
            let images = if prompt == FIRST { pictures() } else { vec![] };
            hub.send(&thread.id, &uuid::Uuid::now_v7().to_string(), prompt, images).await?;
            tokio::time::timeout(Duration::from_secs(20), async {
                while hub.list().await.iter().any(|t| t.state == State::Working) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }).await?;
        }
        if archive {
            hub.patch(&thread.id, &json!({"archived": true})).await?;
        } else {
            // Old Store writes the exact rows left when read receipts never reached disk.
            for (text, status) in [(SENDING, "sending"), (QUEUED, "queued")] {
                let body = Body::User {
                    uuid: uuid::Uuid::now_v7().to_string(), text: text.into(),
                    images: vec![], status: status.into(),
                };
                let mut item = Item { id: 0, ts: 1, body };
                ensure!(hub.store.take_message(&thread.id, &mut item, &pictures())?);
            }
        }
    }
    Ok(())
}

async fn snapshot(hub: &std::sync::Arc<Threads>, retry: bool) -> Result<Value> {
    let mut threads = hub.list().await;
    threads.sort_by_key(|t| !t.archived);
    ensure!(threads.len() == 2 && threads[0].archived && !threads[1].archived);
    ensure!(threads[0].state == State::Idle && threads[1].state == State::Failed);
    ensure!(threads[1].error.as_ref().is_some_and(|s| !s.is_empty()));
    let original = env::var("PHASE")? == "seed";
    ensure!(threads[0].unsent == 0 && threads[1].unsent == if original { 0 } else { 2 });
    let mut history = vec![];
    for t in threads {
        let (_, items) = hub.read(&t.id).await?;
        let mut prompts = vec![];
        let mut replies = vec![];
        let mut results = vec![];
        for item in &items {
            match &item.body {
                Body::User { uuid, text, images, status } => {
                    let pending = matches!(text.as_str(), SENDING | QUEUED);
                    if pending && original {
                        ensure!(status == if text == SENDING { "sending" } else { "queued" });
                    } else if pending {
                        ensure!(status == "uncertain", "unconfirmed message was offered as {status}");
                        let err = hub.again(&t.id, uuid).await.expect_err("ordinary retry must be refused");
                        ensure!(err.to_string().contains("Delivery uncertain"));
                    } else {
                        ensure!(status == "read");
                    }
                    prompts.push(text.as_str());
                    let expected = if text == FIRST || pending { pictures() } else { vec![] };
                    ensure!(images.len() == expected.len());
                    for (id, image) in images.iter().zip(&expected) {
                        let (media, bytes) = hub.store.image(*id)?.expect("missing picture");
                        ensure!(media == image.media && bytes == image.bytes, "picture changed");
                    }
                    if retry {
                        hub.send(&t.id, uuid, text, expected).await?;
                    }
                }
                Body::Text { text, done } => {
                    ensure!(*done);
                    replies.push(text.as_str());
                }
                Body::Turn { result, .. } => results.push(result.as_str()),
                _ => {}
            }
        }
        if t.archived {
            ensure!(prompts == [FIRST, NEXT] && results == ["done", "done"]);
            ensure!(replies.len() == 2 && replies[0].contains(FIRST) && replies[1].contains(NEXT));
        } else {
            ensure!(prompts == [FAILURE, SENDING, QUEUED] && results == ["failed"]);
        }
        // The only allowed migration is pending -> uncertain and the matching list count.
        let mut expected = json!([t, items]);
        if original && !t.archived {
            expected[0]["unsent"] = json!(2);
            for row in expected[1].as_array_mut().expect("history") {
                if matches!(row["status"].as_str(), Some("sending" | "queued")) {
                    row["status"] = json!("uncertain");
                }
            }
        }
        ensure!(!retry || !hub.has_engine(&t.id).await, "unexpected agent start");
        history.push(expected);
    }
    Ok(json!(history))
}

#[tokio::test]
async fn upgrade() -> Result<()> {
    ensure!(PathBuf::from(env::var("STYR_CLAUDE")?).canonicalize()?
        == PathBuf::from(env!("CARGO_BIN_EXE_fake_claude")).canonicalize()?);
    let home = PathBuf::from(env::var("STYR_HOME")?);
    let db = home.join("test.db");
    let baseline = home.join("history.json");
    let original = env::var("PHASE")? == "seed";
    ensure!(db.exists() != original);
    let hub = Threads::new(Store::open(&db)?)?;
    if original {
        seed(&hub, &home.join("../project").canonicalize()?.to_string_lossy()).await?;
        fs::write(&baseline, serde_json::to_vec(&snapshot(&hub, false).await?)?)?;
    } else {
        let before: Value = serde_json::from_slice(&fs::read(baseline)?)?;
        ensure!(snapshot(&hub, true).await? == before, "history changed on startup");
        ensure!(snapshot(&hub, false).await? == before, "duplicate delivery");
    }
    hub.shut_down().await;
    drop(hub);
    let conn = rusqlite::Connection::open(db)?;
    for (table, count) in [("sent", 5), ("images", 6), ("threads", 2)] {
        let sql = format!("SELECT count(*) FROM {table}");
        ensure!(conn.query_row(&sql, [], |r| r.get::<_, i64>(0))? == count);
    }
    ensure!(conn.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))? == "ok");
    fs::write(home.join(env::var("PHASE")?), "passed")?;
    println!("{} passed: 2 threads, 5 messages, 6 pictures, SQLite integrity ok", env::var("PHASE")?);
    Ok(())
}
RUST

run_phase() {
    local revision=$1 phase=$2 source="$scratch/$1"
    if [[ ! -d "$source" ]]; then
        mkdir "$source"
        git archive "$revision" | tar -x -C "$source"
        cp "$scratch/upgrade.rs" "$source/server/tests/upgrade.rs"
    fi
    echo "$phase $revision"
    (
        cd "$source"
        export CARGO_TARGET_DIR="$source/target" STYR_CLAUDE="$source/target/debug/fake_claude"
        PHASE="$phase" cargo test --offline --locked -q -j1 -p styrd --test upgrade -- --nocapture
    )
    test -f "$STYR_HOME/$phase"
}
for old in ff3580e85c1a97cd3e7f7e3bb33f81e5829959d2 4aeaab57aa388b91b3d25eb30f0f72c9394f814e; do
    export STYR_HOME="$scratch/$old-data/home"
    mkdir -p "$STYR_HOME" "$STYR_HOME/../project"
    run_phase "$old" seed
    run_phase "$new" upgrade
    run_phase "$new" restart-1
    run_phase "$new" restart-2
done
