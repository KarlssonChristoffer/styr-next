//! Pretends to be Claude Code, for tests and for trying the window without spending anything. It answers to words in the
//! message: "långsamt", "verktyg", "fråga", "lov", "plan", "krasch", "fel", "lång", "kvar", "döv", "abandoned", "busy",
//! "skriv filer", which really writes in its folder.
//! "bakgrund" (leaves something running).
//! Everything else is echoed. `FAKE_COPY` cuts off its start in a separate copy: "none" before it is made, "partial" halfway, "held"
//! after, and "outlive" also when the server has gone.
//! At the usual pace, the tool in "långsamt" runs until a file named `go` is in the agent's folder. With a pace above 1, for a while.
//! Only as the whole message: "cancel and hold" asks with the ID "shared", reads nothing after the next message, cancels the question
//! when there is a file named `cancel` in its folder, and never asks again. "hold half" does the same with a question so long that
//! only the beginning of a yes gets through. "reuse request" asks twice with that ID. "too much: " and "deep", "long", "wide", "endless",
//! "open" or "errors" says more than Styr can take in.
//! "write file " and a name writes that file in its folder with the Write tool, and names it in the reply.
//! "edit files" changes, adds and deletes files in its folder as the first thing it does, before a word. "commit files" also commits.
//! "gräns" ends the turn on the plan's limit, which opens again in two minutes. While a file named `limit` is in its folder, every turn
//! ends that way. The file has the `rate_limit_info` to tell, or `null` to tell nothing. With `isUsingOverage` in it the turn goes on until
//! it is stopped, and with any status but "rejected" the turn goes on as usual.
//! `FAKE_SCENES` names a file with whole examples, for `tools/gui.mjs`; see `Fake::play`.
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

/// What it answers when a person looks on.
const SAMPLE: &str = "Knappen i kassan heter nu **Betala** i stället för *Fortsätt*. Den låg på två ställen:\n\n- `src/kassa/Knapp.svelte`, som syns på webben\n- `src/kassa/kvitto.ts`, där texten återanvänds i mejlet\n\nTesterna går igenom. Jag ändrade inte engelskan, eftersom den redan säger *Pay*.\n\n```ts\nexport const etikett = (språk: string) => (språk === \"sv\" ? \"Betala\" : \"Pay\");\n```\n\nVill du att jag byter i orderhistoriken också?";

const LIMIT: &str = "You've hit your session limit · resets 3:45pm";

/// Only local_retry sets this folder. Count a queued message separately from a completed turn.
fn retry_note(file: &str, message: &Value) {
    let Some(dir) = std::env::var_os("FAKE_RETRY_NOTES") else { return };
    let path = std::path::PathBuf::from(dir).join(file);
    let mut notes = std::fs::File::options().create(true).append(true).open(path).expect("retry notes");
    writeln!(notes, "{message}").expect("record retry");
}

fn say(v: Value) {
    static SILENT: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::env::var("FAKE_RETRY").as_deref() == Ok("unheard"));
    if *SILENT {
        return;
    }
    let mut out = std::io::stdout().lock();
    writeln!(out, "{v}").and_then(|()| out.flush()).unwrap_or_else(|_| std::process::exit(0));
}

struct Fake {
    input: Receiver<Value>,
    waiting: VecDeque<Value>,
    session: String,
    mode: String,
    cwd: String,
    n: u32,
    /// Slows everything down to a human pace, for looking at the window.
    pace: u64,
    /// Why the example being played ends in an error.
    error: Option<String>,
    /// Queues messages but hears neither an interrupt nor a cancel, so only a kill ends it.
    deaf: bool,
    /// This turn ends on the plan's limit.
    limited: bool,
    #[cfg(windows)]
    slow_exit: bool,
}

/// Set when the agent no longer reads what it is sent, until a file named `go` is in its folder. One named `die`
/// ends it instead, with the exit code in it or 3.
/// The answers it reads after that are listed in a file named `answered`.
static BUSY: AtomicBool = AtomicBool::new(false);

struct Interrupted;
type Step<T = ()> = Result<T, Interrupted>;

impl Fake {
    /// Waits, and meanwhile takes in what comes: a message queues, an interrupt stops.
    fn wait(&mut self, ms: u64) -> Step {
        self.wait_exactly(ms * self.pace)
    }

    fn wait_exactly(&mut self, ms: u64) -> Step {
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        loop {
            match self.input.recv_timeout(end.saturating_duration_since(std::time::Instant::now())) {
                Ok(v) => self.take(v)?,
                Err(RecvTimeoutError::Timeout) => return Ok(()),
                Err(RecvTimeoutError::Disconnected) => std::process::exit(0),
            }
        }
    }

    fn take(&mut self, v: Value) -> Step {
        if self.deaf && v["type"] == "control_request" {
            return Ok(());
        }
        match (v["type"].as_str(), v["request"]["subtype"].as_str()) {
            (Some("user"), _) if words(&v) == "egen tur" => {
                say(json!({"type":"system","subtype":"init","session_id":self.session}));
                say(json!({"type":"command_lifecycle","command_uuid":v["uuid"],"state":"queued"}));
                self.waiting.push_back(v);
                say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"thinking"}}}));
                while !self.waiting.is_empty() {
                    let Ok(request) = self.input.recv() else { return Ok(()) };
                    self.take(request)?;
                }
                // Only an interrupt, never the server's fallback timer, can produce this receipt.
                if self.tool("Bash", json!({"command":"echo test"}), "ok", 30000).is_err() {
                    self.text("interrupt received")?;
                    say(json!({"type":"result","subtype":"error_during_execution","is_error":true}));
                }
            }
            (Some("user"), _) => {
                say(json!({"type":"command_lifecycle","command_uuid":v["uuid"],"state":"queued"}));
                self.waiting.push_back(v);
            }
            (Some("control_request"), Some("initialize")) => {
                say(json!({"type":"control_response","response":{"subtype":"success","request_id":v["request_id"],"response":{
                "models":[{"value":"default","displayName":"Standard","description":"Opus"},{"value":"sonnet","displayName":"Sonnet","description":"Snabb"}],
                "commands":[{"name":"build","description":"Gör en lös idé till tydliga punkter"},{"name":"survey","description":"Se över projektet"},{"name":"compact","description":"Korta ner samtalet"}],
                "current_permission_mode":self.mode}}}))
            }
            (Some("control_request"), Some("cancel_async_message")) => {
                let uuid = &v["request"]["message_uuid"];
                let before = self.waiting.len();
                self.waiting.retain(|m| m["uuid"] != *uuid);
                if self.waiting.len() < before {
                    say(json!({"type":"command_lifecycle","command_uuid":uuid,"state":"cancelled"}));
                }
            }
            (Some("control_request"), Some("interrupt")) => return Err(Interrupted),
            (Some("control_request"), Some("set_permission_mode")) => {
                self.mode = v["request"]["mode"].as_str().unwrap_or("default").into();
                say(json!({"type":"system","subtype":"status","status":null,"permissionMode":self.mode}));
            }
            _ => {}
        }
        Ok(())
    }

    fn text(&mut self, text: &str) -> Step {
        say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"text","text":""}}}));
        let mut left = text;
        while !left.is_empty() {
            let cut = left.char_indices().nth(6).map_or(left.len(), |(i, _)| i);
            say(json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":&left[..cut]}}}));
            left = &left[cut..];
            self.wait(1)?;
        }
        say(json!({"type":"stream_event","event":{"type":"content_block_stop"}}));
        say(json!({"type":"assistant","message":{"model":"fake","content":[{"type":"text","text":text}]}}));
        Ok(())
    }

    /// Waits until the test puts a file named `go` in the folder, however long that takes, and meanwhile takes in what comes.
    fn until_go(&mut self) -> Step {
        while !std::path::Path::new("go").exists() {
            match self.input.recv_timeout(Duration::from_millis(20)) {
                Ok(v) => self.take(v)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => std::process::exit(0),
            }
        }
        Ok(())
    }

    fn tool(&mut self, name: &str, input: Value, output: &str, ms: u64) -> Step {
        self.tool_while(name, input, output, |me| me.wait(ms))
    }

    fn tool_while(&mut self, name: &str, input: Value, output: &str, runs: impl FnOnce(&mut Self) -> Step) -> Step {
        self.n += 1;
        let id = format!("tool-{}-{}", std::process::id(), self.n);
        say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","name":name}}}));
        self.wait(3)?;
        say(json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":name,"input":input}]}}));
        if runs(self).is_err() {
            say(
                json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":true,"content":"interrupted"}]}}),
            );
            return Err(Interrupted);
        }
        say(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":output}]}}));
        // Real Claude Code hands over waiting messages here, between two steps.
        while let Some(next) = self.waiting.pop_front() {
            say(json!({"type":"command_lifecycle","command_uuid":next["uuid"],"state":"started"}));
            self.text(&format!("Uppfattat: {}\n\n", words(&next)))?;
            say(json!({"type":"command_lifecycle","command_uuid":next["uuid"],"state":"completed"}));
        }
        Ok(())
    }

    /// Lines that are JSON, but more than a server can hold for one agent.
    fn too_much(&mut self, how: &str) -> Step {
        let raw = |parts: &[&str], times: usize, middle: &str| {
            let mut out = std::io::stdout().lock();
            let mut print = |text: &str| out.write_all(text.as_bytes()).unwrap_or_else(|_| std::process::exit(0));
            print(parts[0]);
            (0..times).for_each(|_| print(middle));
            print(parts[1]);
            out.flush().unwrap_or_else(|_| std::process::exit(0));
        };
        let megabyte = "x".repeat(1024 * 1024);
        match how {
            "deep" => {
                let (open, close) = ("[".repeat(100_000), "]".repeat(100_000));
                raw(&["{\"type\":\"system\",\"deep\":", "}\n"], 1, &format!("{open}{close}"));
            }
            // Never a line feed.
            "long" => raw(&["{\"type\":\"user\",\"text\":\"", ""], 200, &megabyte),
            "wide" => raw(&["{\"type\":\"user\",\"many\":[0", "]}\n"], 1024, &",0".repeat(1024)),
            // One reply that never ends, and requests nobody has answered.
            "endless" => {
                say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"text","text":""}}}));
                for _ in 0..200 {
                    say(
                        json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":megabyte}}}),
                    );
                }
            }
            "open" => {
                for i in 0..200 {
                    let input = json!({"command":megabyte});
                    say(
                        json!({"type":"control_request","request_id":format!("open-{i}"),"request":{"subtype":"can_use_tool","tool_name":"Bash","input":input}}),
                    );
                }
            }
            // Hidden from the server's memory, not from the reader: it must go on without keeping it.
            "errors" => {
                let mut errors = std::io::stderr().lock();
                (0..200).for_each(|_| errors.write_all(megabyte.as_bytes()).unwrap_or_else(|_| std::process::exit(0)));
                return self.text("still here");
            }
            other => panic!("unknown: {other}"),
        }
        // Only Styr ends it.
        loop {
            self.wait(1000)?;
        }
    }

    fn ask(&mut self, tool: &str, input: Value, more: Value) -> Step<Value> {
        self.n += 1;
        let id = format!("ask-{}-{}", std::process::id(), self.n);
        self.ask_with_id(&id, tool, input, more)
    }

    fn ask_with_id(&mut self, id: &str, tool: &str, input: Value, more: Value) -> Step<Value> {
        let mut request = json!({"subtype":"can_use_tool","tool_name":tool,"input":input});
        for (k, v) in more.as_object().into_iter().flatten() {
            request[k] = v.clone();
        }
        say(json!({"type":"control_request","request_id":id,"request":request}));
        loop {
            match self.input.recv() {
                Ok(v) if v["type"] == "fail-turn" => return Err(Interrupted),
                Ok(v) if v["type"] == "control_response" && v["response"]["request_id"] == id => {
                    return Ok(v["response"]["response"].clone());
                }
                Ok(v) => {
                    if self.take(v).is_err() {
                        say(json!({"type":"control_cancel_request","request_id":id}));
                        return Err(Interrupted);
                    }
                }
                Err(_) => std::process::exit(0),
            }
        }
    }

    /// What Claude Code says when a tool it asked about has run or been refused. A refusal repeats the reason it was given.
    fn decided(&self, tool: &str, reply: &Value) {
        let no = reply["behavior"] != "allow";
        let out = if no { reply["message"].clone() } else { json!("ok") };
        say(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":tool,"is_error":no,"content":out}]}}));
    }

    /// Requests under one ID, in the order the message says, and replies read only where it says `read`. `result` ends the
    /// command as the last reply it read says, `error` without having read any. `fresh` asks under an ID of its own and reads.
    fn one_id(&mut self, steps: &str) -> Step {
        let mut told = Value::Null;
        for step in steps.split(", ") {
            match step.split_once(' ').unwrap_or((step, "")) {
                (kind @ ("ask" | "also" | "another"), command) => {
                    let request = if kind == "ask" { "shared" } else { kind };
                    say(json!({"type":"control_request","request_id":request,"request":{
                        "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":command,"input":{"command":command}
                    }}));
                }
                ("tool", command) => say(json!({"type":"assistant","message":{"content":[
                    {"type":"tool_use","id":command,"name":"Bash","input":{"command":command}}
                ]}})),
                ("fresh", command) => {
                    told = self.ask("Bash", json!({"command":command}), json!({"tool_use_id":command}))?;
                    self.decided(command, &told);
                    self.text(&format!("[{}]", told["behavior"].as_str().unwrap_or("error")))?;
                }
                // An independent refusal with Styr's exact default wording. No reply was read.
                ("refused", command) => {
                    let why = "The user said no to this. Do not try it another way; ask what they want instead.";
                    self.decided(command, &json!({"behavior":"deny","message":why}));
                }
                ("ok", command) => self.decided(command, &json!({"behavior":"allow"})),
                ("no", command) => self.decided(command, &json!({"behavior":"deny","message":"not now"})),
                ("result", command) => self.decided(command, &told),
                ("error", command) => self.decided(command, &json!({"behavior":"deny","message":"gave up"})),
                ("hook", _) => say(json!({"type":"control_request","request_id":"shared","request":{"subtype":"hook_callback"}})),
                ("cancel", _) => say(json!({"type":"control_cancel_request","request_id":"shared"})),
                ("done", _) => say(json!({"type":"result","subtype":"success","is_error":false,"result":"ok"})),
                ("fail", _) => say(json!({"type":"result","subtype":"error_during_execution","is_error":true})),
                ("until", file) => {
                    while !std::path::Path::new(file).exists() {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                }
                (step @ ("read" | "read-third"), _) => {
                    let reply = loop {
                        let Ok(v) = self.input.recv() else { std::process::exit(0) };
                        if v["type"] == "control_response" && v["response"]["request_id"] == "shared" {
                            break v;
                        }
                        if self.take(v).is_err() {
                            say(json!({"type":"control_cancel_request","request_id":"shared"}));
                            return Err(Interrupted);
                        }
                    };
                    told = reply["response"]["response"].clone();
                    if step == "read-third" {
                        // The server can close the pipe before it hears what the agent read.
                        std::fs::write("third-read", told["behavior"].as_str().unwrap()).unwrap();
                    }
                    self.text(&format!("[{}]", told["behavior"].as_str().unwrap_or("error")))?;
                }
                _ => panic!("unknown step: {step}"),
            }
        }
        Ok(())
    }

    /// Every tool here has the engine ID "shared". Steps are split by `;`: `+` starts a command, `*` a question's tool, `>` is a
    /// helper's step, `?` asks for permission, `-` is a result, `!` a failed one, and `@` waits for a file with that name.
    fn shared_tool(&mut self, steps: &str) -> Step {
        for step in steps.split(';') {
            let (what, rest) = step.split_at(1);
            let command = json!({"command":rest});
            let tool = |name: &str| json!({"message":{"content":[{"type":"tool_use","id":"shared","name":name,"input":command}]},"type":"assistant"});
            match what {
                "+" => {
                    say(
                        json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","id":"shared","name":"Bash"}}}),
                    );
                    say(json!({"type":"stream_event","event":{"type":"content_block_stop"}}));
                    say(tool("Bash"));
                }
                "*" => say(tool("AskUserQuestion")),
                ">" => {
                    let mut inner = tool("Read");
                    inner["parent_tool_use_id"] = "shared".into();
                    say(inner);
                }
                "?" => drop(self.ask("Bash", command, json!({"tool_use_id":"shared"}))?),
                "@" => {
                    while !std::path::Path::new(rest).exists() {
                        self.wait(10)?;
                    }
                }
                _ => say(
                    json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"shared","is_error":what == "!","content":rest}]}}),
                ),
            }
        }
        self.text("steps done")
    }

    /// Ends the turn on the plan's limit, as Claude Code does: what it knows about the limit, then an error in place of a reply.
    fn limit(&mut self, said: &str) -> Step {
        let info = if said.to_lowercase().contains("gräns") {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            json!({"status":"rejected","rateLimitType":"five_hour","resetsAt":now + 120})
        } else {
            let Ok(file) = std::fs::read_to_string("limit") else { return Ok(()) };
            serde_json::from_str(&file).expect("limit info")
        };
        if !info.is_null() {
            say(json!({"type":"rate_limit_event","rate_limit_info":info}));
        }
        if info["isUsingOverage"] == true {
            return self.until_go();
        }
        if info.is_null() || info["status"] == "rejected" {
            self.limited = true;
            say(
                json!({"type":"assistant","error":"rate_limit","message":{"model":"<synthetic>","content":[{"type":"text","text":LIMIT}]}}),
            );
        }
        Ok(())
    }

    /// Plays an example. Its steps look like the items the window gets, so a sample conversation can be played as it is.
    /// `status: running`, `done: false` and `hold` stay there until the user stops them or the server ends. An `ask` goes on
    /// with `yes` or `no`. `exit` ends the agent, with `queued` as soon as a message waits.
    fn play(&mut self, steps: &[Value]) -> Step {
        for step in steps {
            match step["kind"].as_str().unwrap_or_default() {
                "thinking" => {
                    say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"thinking"}}}));
                    self.wait_exactly(step["ms"].as_u64().unwrap_or(0))?;
                }
                "text" => self.play_text(step)?,
                "tool" => self.play_tool(step)?,
                "ask" => {
                    let what = step["what"].as_str().unwrap_or_default();
                    let tool = match what {
                        "question" => "AskUserQuestion",
                        "plan" => "ExitPlanMode",
                        _ => step["tool"].as_str().unwrap_or("Bash"),
                    };
                    let mut more = json!({"permission_suggestions": step["rules"]});
                    self.n += 1;
                    let id = format!("tool-{}-{}", std::process::id(), self.n);
                    if what == "permission" {
                        say(
                            json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":tool,"input":step["input"]}]}}),
                        );
                        more["tool_use_id"] = json!(id);
                    }
                    let reply = self.ask(tool, step["input"].clone(), more)?;
                    if what == "permission" {
                        self.decided(&id, &reply);
                    }
                    let next = if reply["behavior"] == "allow" { "yes" } else { "no" };
                    self.play(step[next].as_array().map_or(&[], Vec::as_slice))?;
                }
                "hold" => self.hold()?,
                "exit" => {
                    while step["queued"] == true && self.waiting.is_empty() {
                        self.wait_exactly(20)?;
                    }
                    eprintln!("{}", step["error"].as_str().unwrap_or("The example ends here"));
                    std::process::exit(3);
                }
                "turn" => self.error = step["error"].as_str().map(String::from),
                // What the user said is there already.
                "user" => {}
                other => panic!("unknown step in an example: {other}"),
            }
        }
        Ok(())
    }

    fn hold(&mut self) -> Step {
        loop {
            self.wait_exactly(1000)?;
        }
    }

    /// All at once, or with `ms` between every few letters.
    fn play_text(&mut self, step: &Value) -> Step {
        let text = step["text"].as_str().unwrap_or_default();
        let ms = step["ms"].as_u64().unwrap_or(0);
        say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"text","text":""}}}));
        let letters: Vec<char> = text.chars().collect();
        for part in letters.chunks(if ms == 0 { usize::MAX } else { 6 }) {
            let part: String = part.iter().collect();
            say(json!({"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":part}}}));
            self.wait_exactly(ms)?;
        }
        if step["done"] == false {
            self.hold()?;
        }
        say(json!({"type":"stream_event","event":{"type":"content_block_stop"}}));
        say(json!({"type":"assistant","message":{"model":"fake","content":[{"type":"text","text":text}]}}));
        Ok(())
    }

    fn play_tool(&mut self, step: &Value) -> Step {
        self.n += 1;
        let id = format!("tool-{}-{}", std::process::id(), self.n);
        let name = &step["name"];
        say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"tool_use","name":name}}}));
        say(json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":name,"input":step["input"]}]}}));
        let done = if step["status"] == "running" { self.hold() } else { self.wait_exactly(step["ms"].as_u64().unwrap_or(0)) };
        let mut content = vec![json!({"type":"text","text":step["output"].as_str().unwrap_or_default()})];
        for data in step["images"].as_array().into_iter().flatten() {
            content.push(json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}));
        }
        if done.is_err() {
            content = vec![json!({"type":"text","text":"interrupted"})];
        }
        let failed = done.is_err() || step["status"] == "failed";
        say(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":failed,"content":content}]}}));
        done
    }

    fn turn(&mut self, m: &Value) -> Step {
        let said = words(m);
        if let Some(steps) = scene(&said) {
            return self.play(&steps);
        }
        self.limit(&said)?;
        if self.limited {
            return Ok(());
        }
        let has = |w: &str| said.to_lowercase().contains(w);
        if said == "edit files" || said == "commit files" {
            edit_files(std::path::Path::new(&self.cwd), said == "commit files");
        }
        say(json!({"type":"stream_event","event":{"type":"content_block_start","content_block":{"type":"thinking"}}}));
        // Even the first wait handles incoming commands, including an immediate stop.
        #[cfg(windows)]
        if said == "copy worker" {
            start_worker(std::path::Path::new(&self.cwd));
            self.slow_exit = true;
        }
        if has("döv") {
            self.deaf = true;
            loop {
                self.wait(1000)?;
            }
        }
        self.wait(10)?;
        if let Some(steps) = said.strip_prefix("one id: ") {
            return self.one_id(steps);
        }
        if let Some(steps) = said.strip_prefix("shared tool: ") {
            return self.shared_tool(steps);
        }
        if let Some(how) = said.strip_prefix("too much: ") {
            return self.too_much(how);
        }
        if said == "reuse request" {
            let first = self.ask_with_id("shared", "Bash", json!({"command":"echo FIRST"}), json!({"tool_use_id":"FIRST"}))?;
            self.decided("FIRST", &first);
            let second = self.ask_with_id("shared", "Bash", json!({"command":"echo SECOND"}), json!({}))?;
            return self.text(if second["behavior"] == "allow" { "second allowed" } else { "second denied" });
        }
        if said == "overlap requests" || said == "overlap hook" {
            // Every answer it gets is listed in `answered`. The second request comes when a file named `overlap` does.
            BUSY.store(true, Ordering::Relaxed);
            say(
                json!({"type":"control_request","request_id":"shared","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo FIRST"}}}),
            );
            while !std::path::Path::new("overlap").exists() {
                self.wait(10)?;
            }
            let more = if said == "overlap hook" { json!({"subtype":"hook_callback"}) } else { json!({}) };
            self.ask_with_id("shared", "Bash", json!({"command":"echo SECOND"}), more)?;
            // One answer cannot say which of the two it was for. The other still waits when the ID is used again.
            let third = self.ask_with_id("shared", "Bash", json!({"command":"echo THIRD"}), json!({}))?;
            return self.text(if third["behavior"] == "allow" { "third allowed" } else { "third denied" });
        }
        if let Some(name) = said.strip_prefix("write file ") {
            let path = std::path::Path::new(&self.cwd).join(name);
            let text = "# A plan\n\nFirst **this**, then `that`.\n";
            std::fs::create_dir_all(path.parent().expect("a folder")).and_then(|()| std::fs::write(&path, text)).expect("a file");
            self.tool("Write", json!({"file_path":path,"content":text}), "File created successfully", 5)?;
            return self.text(&format!("I wrote {name}, and nothing in missing/{name}. See line 3 in `{name}:3`."));
        }
        if has("bakgrund") {
            say(json!({"type":"system","subtype":"task_started","task_id":"server","is_backgrounded":true}));
        }
        if has("kvar") {
            // Something left in the background asks, and nobody waits for it before the turn is done.
            self.n += 1;
            let command = if has("large request") { "x".repeat(2_000_000) } else { "git fetch".into() };
            let request = json!({"subtype":"can_use_tool","tool_name":"Bash","input":{"command":command}});
            say(json!({"type":"control_request","request_id":format!("ask-{}-{}", std::process::id(), self.n),"request":request}));
            self.wait(10)?;
        }
        if has("abandoned") {
            // The agent ends, but what it started holds its pipes, so nobody hears from them that it is gone.
            let me = std::env::current_exe().expect("own path");
            drop(std::process::Command::new(me).arg("--left-behind").spawn().expect("a child"));
            std::process::exit(3);
        }
        if said == "cancel and hold" || said == "hold half" {
            // Asks, reads no more, and cancels when told, without ever using the ID again. Only its end lets another agent do that.
            BUSY.store(true, Ordering::Relaxed);
            let command = if said == "hold half" { "x".repeat(2_000_000) } else { "echo OLD".into() };
            // The replacement agent uses both IDs again. Neither record belongs to the new process.
            say(json!({"type":"control_request","request_id":"shared","request":{
                "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"FIRST","input":{"command":command}
            }}));
            while !std::path::Path::new("cancel").exists() {
                self.wait(10)?;
            }
            say(json!({"type":"control_cancel_request","request_id":"shared"}));
            self.text("cancelled")?;
            loop {
                self.wait(1000)?;
            }
        }
        if said == "cancel queued" || said == "cancel partial" {
            BUSY.store(true, Ordering::Relaxed);
            let command = if said == "cancel partial" { "x".repeat(2_000_000) } else { "FIRST".into() };
            say(
                json!({"type":"control_request","request_id":"shared","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":command}}}),
            );
            while !std::path::Path::new("cancel").exists() {
                self.wait(10)?;
            }
            say(json!({"type":"control_cancel_request","request_id":"shared"}));
            let second = self.ask_with_id("shared", "Bash", json!({"command":"SECOND"}), json!({}))?;
            return self.text(if second["behavior"] == "allow" { "second allowed" } else { "second denied" });
        }
        if has("busy") {
            BUSY.store(true, Ordering::Relaxed);
        }
        if has("krasch") {
            eprintln!("fake crash");
            std::process::exit(3);
        }
        if has("fel") {
            return Ok(());
        }
        if has("långsamt") {
            let input = json!({"command":"npm run build","description":"Bygg projektet"});
            self.tool_while("Bash", input, "klart", |me| if me.pace > 1 { me.wait(3000) } else { me.until_go() })?;
        }
        if has("lista") {
            for (i, step) in ["Läs koden i kassan", "Byt namn på knappen", "Kör testerna"].iter().enumerate() {
                self.tool("TaskCreate", json!({"subject":step}), &format!("Task #{} created successfully: {step}", i + 1), 5)?;
            }
            for i in 1..=3 {
                self.tool("TaskUpdate", json!({"taskId":i.to_string(),"status":"in_progress"}), "ok", 5)?;
                self.tool("Read", json!({"file_path":format!("C:\\proj\\src\\del{i}.ts")}), "1\tconst a = 1;", 250)?;
                self.tool("TaskUpdate", json!({"taskId":i.to_string(),"status":"completed"}), "ok", 5)?;
            }
        }
        if has("verktyg") {
            self.text("Jag tittar på koden först.\n\n")?;
            self.tool("Read", json!({"file_path":"C:\\proj\\src\\app.ts"}), "1\tconst a = 1;", 40)?;
            self.tool("Grep", json!({"pattern":"openThread","path":"src"}), "src/app.ts\nsrc/list.ts", 40)?;
            self.tool("Edit", json!({"file_path":"C:\\proj\\src\\app.ts","old_string":"const a = 1;\nconst b = 2;","new_string":"const a = 2;\nconst b = 2;\nconst c = 3;"}), "ok", 40)?;
            self.tool("Bash", json!({"command":"npm test","description":"Kör testerna"}), "12 tester gick igenom", 60)?;
        }
        if has("skriv filer") {
            // No model answers faster than this. Styr looks at the folder meanwhile.
            self.wait(400)?;
            let dir = std::path::PathBuf::from(&self.cwd);
            let mut readme = std::fs::read_to_string(dir.join("README.md")).unwrap_or_default();
            readme.push_str("\nSay hello with `greeting.txt`.\n");
            let picture: &[u8] = b"\x89PNG\r\n\x1a\n\0";
            for (name, text) in [("README.md", readme.as_bytes()), ("greeting.txt", b"Hello\nand welcome\n"), ("logo.png", picture)] {
                std::fs::write(dir.join(name), text).expect("a file");
                let input = json!({"file_path":dir.join(name),"content":String::from_utf8_lossy(text)});
                self.tool("Write", input, "ok", 40)?;
            }
        }
        if has("fråga") {
            let q = json!({"questions":[{"question":"Vilken färg ska knappen ha?","header":"Färg","multiSelect":false,"options":[{"label":"Röd","description":"Syns mest"},{"label":"Grön","description":"Lugnare"}]}]});
            let got = self.ask("AskUserQuestion", q, json!({}))?;
            self.text(&format!("Du valde {}.", got["updatedInput"]["answers"]["Vilken färg ska knappen ha?"].as_str().unwrap_or("inget")))?;
            return Ok(());
        }
        if has("lov") {
            let input = json!({"command":"git push origin min-gren","description":"Skicka grenen till GitHub"});
            let rules = json!([{"type":"addRules","behavior":"allow","rules":[{"toolName":"Bash","ruleContent":"git push:*"}],"destination":"localSettings"}]);
            self.n += 1;
            let id = format!("tool-{}-{}", std::process::id(), self.n);
            say(json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Bash","input":input}]}}));
            let got = self.ask("Bash", input, json!({"permission_suggestions":rules,"tool_use_id":id}))?;
            let (no, out) = (got["behavior"] != "allow", got["message"].as_str().unwrap_or("min-gren -> min-gren"));
            say(json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"is_error":no,"content":out}]}}));
            let kept = got["updatedPermissions"][0]["destination"].as_str().unwrap_or("-").to_string();
            if self.pace > 1 {
                return self.text(if no {
                    "Då låter jag bli. Säg till när jag ska skicka den."
                } else {
                    "Grenen är uppe på GitHub."
                });
            }
            self.text(&format!("Svar: {} {kept} {}", got["behavior"].as_str().unwrap_or("?"), got["message"].as_str().unwrap_or("")))?;
            return Ok(());
        }
        if has("bild") {
            self.n += 1;
            let id = format!("tool-{}-{}", std::process::id(), self.n);
            say(
                json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":id,"name":"Read","input":{"file_path":"C:\\proj\\skarm.png"}}]}}),
            );
            // One lavender pixel.
            let data = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNYuvrdfwAH0gOuVn5zCwAAAABJRU5ErkJggg==";
            say(
                json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":id,"content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":data}}]}]}}),
            );
        }
        if has("plan") {
            let got = self.ask("ExitPlanMode", json!({"plan":"# Plan\n\n1. Läs koden\n2. Ändra knappen\n3. Kör testerna"}), json!({}))?;
            self.text(if got["behavior"] == "allow" { "Planen är godkänd." } else { "Jag ändrar planen." })?;
            return Ok(());
        }
        if has("lång") && !has("långsamt") {
            let part = "Här är ett **stycke** med `kod` och en [länk](https://example.com).\n\n- första\n- andra\n\n```ts\nconst x = items.map((i) => i.id);\n```\n\n";
            return self.text(&part.repeat(25));
        }
        if let Some(steps) = scene("*") {
            return self.play(&steps);
        }
        if self.pace > 1 {
            return self.text(SAMPLE);
        }
        self.text(&format!("Du skrev: {said}"))
    }
}

/// What the file in `FAKE_SCENES` says to do for a message with exactly these words. "*" is for one nothing else reacts to.
fn scene(said: &str) -> Option<Vec<Value>> {
    let path = std::env::var_os("FAKE_SCENES")?;
    let all: Value = serde_json::from_slice(&std::fs::read(path).expect("the examples")).expect("examples as JSON");
    all[said].as_array().cloned()
}

fn words(m: &Value) -> String {
    m["message"]["content"].as_array().into_iter().flatten().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join(" ")
}

fn edit_files(dir: &std::path::Path, commit: bool) {
    std::fs::write(dir.join("README.md"), "changed by the agent").expect("a file");
    std::fs::create_dir_all(dir.join("made")).expect("a folder");
    std::fs::write(dir.join("made/by agent.txt"), "new").expect("a file");
    std::fs::remove_file(dir.join("old.txt")).ok();
    for args in [&["add", "-A"][..], &["commit", "--quiet", "-m", "by the agent"]].iter().filter(|_| commit) {
        let mut git = std::process::Command::new("git");
        git.args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(*args).current_dir(dir);
        assert!(git.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).status().expect("git").success());
    }
}

/// With `FAKE_RECEIPTS`, every start, decision and message is listed in that file as it is read, after the process ID.
fn receipt(what: &str) {
    let Some(path) = std::env::var_os("FAKE_RECEIPTS") else { return };
    let mut file = std::fs::File::options().create(true).append(true).open(path).expect("a file");
    // One write, so two agents never share a line.
    file.write_all(format!("{} {what}\n", std::process::id()).as_bytes()).expect("a line");
}

/// Its folder, or with `--worktree` a working copy inside it on a branch of its own, made by Git as the real one does. A name
/// that is there already is opened again. `FAKE_COPY` makes it get no further than that; see `stuck`.
fn cwd(input: &Receiver<Value>) -> String {
    let mut dir = std::env::current_dir().unwrap_or_default();
    let mut args = std::env::args().skip_while(|a| a != "--worktree");
    if args.next().is_none() {
        return dir.to_string_lossy().into();
    }
    let name = args.next().filter(|a| !a.starts_with('-')).unwrap_or_else(|| format!("kopia-{}", std::process::id()));
    let how = std::env::var("FAKE_COPY").unwrap_or_default();
    if how == "none" {
        stuck(input, false);
    }
    let copy = dir.join(".claude").join("worktrees").join(&name);
    if !copy.exists() {
        let mut git = std::process::Command::new("git");
        git.args(["worktree", "add", "--quiet", "-b", &format!("worktree-{name}")]);
        if how == "partial" {
            git.arg("--no-checkout");
        }
        let made = git.arg(&copy).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).status().expect("git");
        assert!(made.success(), "git worktree add: {made}");
    }
    #[cfg(windows)]
    if how == "worker" {
        start_worker(&copy);
        std::process::exit(3);
    }
    if !how.is_empty() {
        std::fs::write(dir.join("stuck"), "").expect("a file");
        stuck(input, how == "outlive");
    }
    dir = copy;
    dir.to_string_lossy().into()
}

/// Says nothing more until it is stopped or its input closes. One that outlives its server goes on until there is a file named
/// `go` in its folder.
fn stuck(input: &Receiver<Value>, outlive: bool) -> ! {
    while input.recv().is_ok_and(|v| v["request"]["subtype"] != "interrupt") {}
    let since = std::time::Instant::now();
    while outlive && !std::path::Path::new("go").exists() && since.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::process::exit(0)
}

/// A background worker with no connection to the agent's pipes. The server sees the agent exit immediately.
#[cfg(windows)]
fn start_worker(copy: &std::path::Path) {
    use std::os::windows::io::AsRawHandle;
    use std::process::{Command, Stdio};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetHandleInformation(handle: *mut std::ffi::c_void, mask: u32, flags: u32) -> i32;
    }
    // SAFETY: clear HANDLE_FLAG_INHERIT only on this fake agent's three live standard handles.
    for handle in [std::io::stdin().as_raw_handle(), std::io::stdout().as_raw_handle(), std::io::stderr().as_raw_handle()] {
        assert_ne!(unsafe { SetHandleInformation(handle, 1, 0) }, 0);
    }
    let worker = Command::new(std::env::current_exe().unwrap())
        .arg("--copy-worker")
        .current_dir(copy)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // Deliberately leave this child behind. It exits on the test's signal, a deadline or server shutdown.
    drop(worker);
}

fn main() {
    if std::env::var("FAKE_RETRY").as_deref() == Ok("broken") {
        std::process::exit(3);
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("--copy-worker") {
        let began = std::time::Instant::now();
        std::fs::write("worker", std::process::id().to_string()).unwrap();
        while !std::path::Path::new("go").exists() && began.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(20));
        }
        std::fs::write("finished", "work saved").unwrap();
        return;
    }
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "agents") {
        // `claude agents --json`: who has a conversation now, as the test wrote it in `FAKE_AGENTS`.
        let open = std::env::var_os("FAKE_AGENTS").and_then(|file| std::fs::read_to_string(file).ok());
        println!("{}", open.unwrap_or_else(|| "[]".into()));
        return;
    }
    if args.iter().any(|a| a == "--left-behind") {
        // Asks when its parent has had the time to end, so the test knows that nobody can hear the answer.
        std::thread::sleep(Duration::from_millis(700));
        let request = json!({"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"git fetch"}});
        say(json!({"type":"control_request","request_id":format!("ask-{}", std::process::id()),"request":request}));
        std::thread::sleep(Duration::from_secs(5));
        return;
    }
    let after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    let resumed = after("--resume");
    if resumed.as_deref() == Some("borta") {
        eprintln!("No conversation found with session ID: borta");
        std::process::exit(1);
    }
    let (tx, input) = channel();
    receipt("start");
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let read: Value = serde_json::from_str(&line).unwrap_or(Value::Null);
            match read["type"].as_str() {
                Some("control_response") => receipt(read["response"]["response"]["behavior"].as_str().unwrap_or("error")),
                Some("user") => {
                    retry_note("sent", &read);
                    receipt(&words(&read));
                }
                _ => {}
            }
            if BUSY.load(Ordering::Relaxed) && read["type"] == "control_response" {
                // What got through to it, whatever it then does with it.
                let mut file = std::fs::File::options().create(true).append(true).open("answered").expect("a file");
                writeln!(file, "{}", read["response"]["response"]["behavior"]).expect("a line");
            }
            if tx.send(read).is_err() {
                return;
            }
            let since = std::time::Instant::now();
            let mut failed = false;
            while BUSY.load(Ordering::Relaxed) && !std::path::Path::new("go").exists() {
                // Fail the turn without reading the answer or cancelling its request.
                if !failed && std::path::Path::new("fail-turn").exists() {
                    failed = true;
                    if tx.send(json!({"type":"fail-turn"})).is_err() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
                if std::path::Path::new("die").exists() {
                    let code = std::fs::read_to_string("die").ok().and_then(|code| code.trim().parse().ok());
                    std::process::exit(code.unwrap_or(3));
                }
                if since.elapsed() > Duration::from_secs(60) {
                    // The test that wanted this is gone.
                    std::process::exit(0);
                }
            }
        }
    });
    let pace = std::env::var("FAKE_PACE").ok().and_then(|p| p.parse().ok()).unwrap_or(1);
    let cwd = cwd(&input);
    let mut me = Fake {
        input,
        waiting: VecDeque::new(),
        session: resumed.unwrap_or_else(|| format!("fake-{}", std::process::id())),
        mode: after("--permission-mode").unwrap_or_else(|| "auto".into()),
        cwd,
        n: 0,
        pace,
        error: None,
        deaf: false,
        limited: false,
        #[cfg(windows)]
        slow_exit: false,
    };
    loop {
        let Some(m) = me.waiting.pop_front() else {
            match me.input.recv() {
                // An interrupt with nothing to stop is nothing.
                Ok(v) => drop(me.take(v)),
                Err(_) => {
                    #[cfg(windows)]
                    if me.slow_exit {
                        // A copy agent finishing its own cleanup after stdin closes.
                        let dir = std::path::Path::new(&me.cwd);
                        let since = std::time::Instant::now();
                        std::thread::sleep(Duration::from_millis(350));
                        while dir.join("hold-agent").exists() && since.elapsed() < Duration::from_secs(30) {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                        std::fs::write(dir.join("agent-ended"), "").unwrap();
                    }
                    return;
                }
            }
            continue;
        };
        say(json!({"type":"command_lifecycle","command_uuid":m["uuid"],"state":"started"}));
        say(
            json!({"type":"system","subtype":"init","session_id":me.session,"model":after("--model").unwrap_or_else(|| "claude-fake".into()),"permissionMode":me.mode,"cwd":me.cwd}),
        );
        say(json!({"type":"system","subtype":"status","status":"requesting"}));
        // Hold the gap between turns open until the test withdraws the queued message.
        if words(&m) == "vänta mellan turer" {
            while me.waiting.is_empty() {
                let Ok(v) = me.input.recv() else { return };
                drop(me.take(v));
            }
            say(json!({"type":"result","subtype":"success","is_error":false,"result":"ok"}));
            say(json!({"type":"command_lifecycle","command_uuid":m["uuid"],"state":"completed"}));
            while !me.waiting.is_empty() {
                let Ok(v) = me.input.recv() else { return };
                drop(me.take(v));
            }
            continue;
        }
        let failed = words(&m).to_lowercase().contains("fel");
        match me.turn(&m) {
            Ok(()) if std::mem::take(&mut me.limited) => {
                say(json!({"type":"result","subtype":"success","is_error":true,"api_error_status":429,"result":LIMIT}))
            }
            Ok(()) if failed => {
                say(json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"API Error: 529 overloaded"}))
            }
            Ok(()) if me.error.is_some() => {
                say(json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":me.error.take()}))
            }
            Ok(()) => {
                retry_note("done", &m);
                say(json!({"type":"result","subtype":"success","is_error":false,"result":"ok"}));
            }
            Err(Interrupted) => say(json!({"type":"result","subtype":"error_during_execution","is_error":true})),
        }
        say(json!({"type":"command_lifecycle","command_uuid":m["uuid"],"state":"completed"}));
    }
}
