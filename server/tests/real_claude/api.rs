//! A stand-in for the service behind Claude Code, so the real program runs without an account and costs nothing. It does what a
//! message lists, one tool at a time, as a model asked to do so would.
use anyhow::Result;
use axum::{Json, Router, body::Body, extract::State, http::StatusCode, response::IntoResponse, response::Response};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, atomic::AtomicU16, atomic::AtomicUsize, atomic::Ordering};
use std::time::Duration;

/// How every message to the agent begins. The steps follow, one on each line: `- Bash: …`, `- Write: file | text`,
/// `- AskUserQuestion: question | option | option`, `- Plan: …`, `- Bash in the background: …`, `- Agent that runs one command: …`,
/// `- Count: 300` and last `- Reply: …`.
pub const ASKED: &str =
    "Do these steps in order, with one tool call for each, and nothing else. If a step is refused, go on with the next one.";

#[derive(Clone, Default)]
pub struct Api {
    /// What Claude Code has sent, apart from small requests of its own that offer no tools.
    pub heard: Arc<Mutex<Vec<Value>>>,
    /// Answers every request with this HTTP status when it is not 0.
    pub refuse: Arc<AtomicU16>,
    count: Arc<AtomicUsize>,
}

impl Api {
    pub async fn start() -> Result<(Self, u16)> {
        let api = Self::default();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let router = Router::new().route("/v1/messages", axum::routing::post(reply)).fallback(|| async { StatusCode::NOT_FOUND });
        let router = router.layer(axum::extract::DefaultBodyLimit::disable()).with_state(api.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Ok((api, port))
    }

    /// How many requests had this in their conversation.
    pub fn times_heard(&self, words: &str) -> usize {
        self.heard.lock().unwrap().iter().filter(|r| r.to_string().contains(words)).count()
    }
}

/// Every text in a message, whatever it is wrapped in.
fn texts(content: &Value) -> Vec<&str> {
    match content {
        Value::String(text) => vec![text],
        Value::Array(blocks) => blocks.iter().filter_map(|b| b["text"].as_str()).collect(),
        _ => vec![],
    }
}

/// What is left to do of what the conversation asks for.
fn left(messages: &[Value]) -> (VecDeque<(String, String)>, Vec<String>) {
    let (mut steps, mut replies) = (VecDeque::new(), vec![]);
    for m in messages {
        if m["role"] == "assistant" {
            for block in m["content"].as_array().into_iter().flatten() {
                match block["type"].as_str() {
                    Some("tool_use") => drop(steps.pop_front()),
                    Some("text") => (steps, replies) = Default::default(),
                    _ => {}
                }
            }
            continue;
        }
        for text in texts(&m["content"]) {
            if text.contains("[Request interrupted by user") {
                (steps, replies) = Default::default();
            }
            let Some((_, list)) = text.split_once(ASKED) else { continue };
            for step in list.lines().filter_map(|l| l.strip_prefix("- ")) {
                let Some((kind, what)) = step.split_once(": ") else { continue };
                match kind {
                    "Reply" => replies.push(what.to_string()),
                    // The plan goes into a file of Claude Code's own first.
                    "Plan" => steps.extend([("PlanFile".into(), what.into()), ("ExitPlanMode".into(), String::new())]),
                    _ => steps.push_back((kind.to_string(), what.to_string())),
                }
            }
        }
    }
    (steps, replies)
}

/// Where Claude Code said that the plan is to be written.
fn plan_file(request: &Value) -> String {
    let all =
        [&request["system"], &Value::Null].into_iter().chain(request["messages"].as_array().into_iter().flatten().map(|m| &m["content"]));
    let words = all.flat_map(texts).flat_map(|t| t.split(|c: char| c.is_whitespace() || "`\"'()".contains(c)));
    let found = words.map(|w| w.trim_end_matches(['.', ',', ':'])).rfind(|w| w.contains("plans") && w.ends_with(".md"));
    found.unwrap_or("no-plan-file-was-named.md").into()
}

fn tool(kind: &str, what: &str, request: &Value) -> (String, Value) {
    let parts: Vec<&str> = what.split(" | ").collect();
    let (name, input) = match kind {
        "Bash" => ("Bash", json!({ "command": what, "description": "A step of the trial" })),
        "Bash in the background" => ("Bash", json!({ "command": what, "description": "A step of the trial", "run_in_background": true })),
        "Agent that runs one command" => {
            let prompt = format!("{ASKED}\n- Bash: {what}\n- Reply: HELPED");
            ("Agent", json!({ "description": "A step of the trial", "prompt": prompt, "subagent_type": "general-purpose" }))
        }
        "Write" => ("Write", json!({ "file_path": parts[0], "content": parts[1] })),
        "PlanFile" => ("Write", json!({ "file_path": plan_file(request), "content": what })),
        "ExitPlanMode" => ("ExitPlanMode", json!({})),
        "AskUserQuestion" => {
            let options: Vec<Value> = parts[1..].iter().map(|o| json!({ "label": o, "description": o })).collect();
            let question = json!({ "question": parts[0], "header": "Trial", "multiSelect": false, "options": options });
            ("AskUserQuestion", json!({ "questions": [question] }))
        }
        other => panic!("the trial knows no step called {other}"),
    };
    (name.into(), input)
}

fn event(kind: &str, mut more: Value) -> String {
    more["type"] = kind.into();
    format!("event: {kind}\ndata: {more}\n\n")
}

async fn reply(State(api): State<Api>, Json(request): Json<Value>) -> Response {
    let refuse = api.refuse.load(Ordering::SeqCst);
    if refuse != 0 {
        let error = json!({ "type": "error", "error": { "type": "api_error", "message": "refused by the trial" } });
        return (StatusCode::from_u16(refuse).unwrap(), Json(error)).into_response();
    }
    let n = api.count.fetch_add(1, Ordering::SeqCst);
    let (mut steps, mut replies) = (VecDeque::new(), vec!["ok".to_string()]);
    if request["tools"].as_array().is_some_and(|t| !t.is_empty()) {
        (steps, replies) = left(request["messages"].as_array().map_or(&[], Vec::as_slice));
        if replies.is_empty() {
            // Nothing asked for in steps, such as a summary of the conversation.
            replies.push("ok".into());
        }
        api.heard.lock().unwrap().push(request.clone());
    }
    let message = json!({ "id": format!("msg_{n}"), "type": "message", "role": "assistant", "model": request["model"], "content": [],
        "stop_reason": null, "stop_sequence": null, "usage": { "input_tokens": 5, "output_tokens": 1 } });
    let mut out = vec![event("message_start", json!({ "message": message }))];
    let mut pause = Duration::ZERO;
    let why = match steps.pop_front() {
        Some((kind, what)) if kind != "Count" => {
            let (name, input) = tool(&kind, &what, &request);
            let block = json!({ "type": "tool_use", "id": format!("toolu_{n}"), "name": name, "input": {} });
            out.push(event("content_block_start", json!({ "index": 0, "content_block": block })));
            let delta = json!({ "type": "input_json_delta", "partial_json": input.to_string() });
            out.push(event("content_block_delta", json!({ "index": 0, "delta": delta })));
            "tool_use"
        }
        counting => {
            let words = match counting {
                Some((_, to)) => {
                    pause = Duration::from_millis(20);
                    (1..=to.parse().unwrap()).map(|n: u32| format!("{n}\n")).collect()
                }
                None => vec![replies.join(" ")],
            };
            out.push(event("content_block_start", json!({ "index": 0, "content_block": { "type": "text", "text": "" } })));
            out.extend(
                words.iter().map(|w| event("content_block_delta", json!({ "index": 0, "delta": { "type": "text_delta", "text": w } }))),
            );
            "end_turn"
        }
    };
    out.push(event("content_block_stop", json!({ "index": 0 })));
    out.push(event("message_delta", json!({ "delta": { "stop_reason": why, "stop_sequence": null }, "usage": { "output_tokens": 5 } })));
    out.push(event("message_stop", json!({})));
    let stream = futures::stream::unfold(out.into_iter(), move |mut out| async move {
        let next = out.next()?;
        tokio::time::sleep(pause).await;
        Some((Ok::<_, std::io::Error>(next), out))
    });
    ([("content-type", "text/event-stream")], Body::from_stream(stream)).into_response()
}
