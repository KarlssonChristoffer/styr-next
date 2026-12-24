//! What a thread is made of. The window gets these as JSON (`app/src/lib/types.ts` mirrors them).
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Whose turn it is.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Working,
    /// A question, a plan or a permission waits for the user.
    NeedsYou,
    /// The last turn failed or was cut off.
    Failed,
}

/// What the agent does right now, for the line that says so.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Activity {
    /// starting, waiting, thinking, writing, tool, compacting, retrying, stopping
    pub phase: String,
    pub since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Thread {
    pub id: String,
    pub title: String,
    pub cwd: String,
    /// Its engine starts in a working copy of the folder, on a branch of its own. False again once it is there: then `cwd`
    /// is that copy.
    #[serde(default)]
    pub copy: bool,
    /// How far that has come, while `copy` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copying: Option<crate::copy::Copying>,
    /// Which project `cwd` was when the thread was made, while `copy` is true. See `identity.rs`. None is from a version that
    /// did not save it, or from a file system that cannot tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// None means what the user's own Claude Code settings say.
    pub model: Option<String>,
    pub mode: Option<String>,
    /// What Claude Code said it runs with.
    pub model_now: Option<String>,
    pub mode_now: Option<String>,
    /// Claude Code's id of the conversation, for going on with it after a restart.
    pub session: Option<String>,
    pub state: State,
    pub activity: Option<Activity>,
    pub created: i64,
    pub updated: i64,
    pub archived: bool,
    /// Something happened since the user last looked.
    pub unread: bool,
    /// What it waits for: `what` as in `Body::Ask`, and `text` in the agent's words.
    #[serde(default)]
    pub wants: Option<Value>,
    /// Why the last turn failed.
    #[serde(default)]
    pub error: Option<String>,
    /// The question the last answer ended with. Gone when the user writes.
    #[serde(default)]
    pub question: Option<String>,
    /// compat-until: 2027-01-23. Older windows only know the flag.
    #[serde(default)]
    pub asked: bool,
    /// Messages needing review: failed or uncertain, not yet retried or taken back.
    #[serde(default)]
    pub unsent: usize,
    /// The agent may not have read an answer given between turns before the server or connection ended.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub answer_unconfirmed: bool,
    /// The plan's usage limit stopped the last turn. An older server drops this when it saves the thread, and so also the user's
    /// choice to go on: then nothing starts by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<crate::threads::limit::Limit>,
    /// The user has had the command for going on in a terminal, so somebody else may have the conversation.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub terminal: bool,
    /// How far the user has been told of what others have added to the conversation, by Claude Code's own times. None: since `created`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub followed: Option<i64>,
    /// The user took back a chosen mode, and no agent has started since. The conversation itself may still end in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mode_dropped: bool,
    /// The agent rests, but something it started still runs or waits. Only true while the agent runs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    pub branch: Option<String>,
    pub pr: Option<Value>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    pub id: i64,
    pub ts: i64,
    #[serde(flatten)]
    pub body: Body,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Body {
    /// `status`: sending, queued (waits for the agent's next step), read, failed (not read), uncertain (no
    /// confirmation after a restart or a lost SSH connection, also when sent again and still not read).
    User {
        uuid: String,
        text: String,
        images: Vec<i64>,
        status: String,
    },
    Text {
        text: String,
        done: bool,
    },
    /// `status`: running, ok, failed, stopped. `inside`: what a helper agent does now.
    Tool {
        tool_id: String,
        /// Overlapping engine IDs make the outcome unknowable. Status only tracks the lifecycle in this case.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        outcome_unknown: bool,
        name: String,
        input: Value,
        output: String,
        status: String,
        ended: Option<i64>,
        inside: Option<Value>,
        steps: u32,
        /// Pictures it gave back, such as a screenshot the agent looked at.
        #[serde(default)]
        images: Vec<i64>,
    },
    /// `what`: permission, question, plan. `status`: open, allowed, denied, answered, gone.
    Ask {
        request: String,
        #[serde(default)]
        tool_id: Option<String>,
        what: String,
        tool: String,
        input: Value,
        rules: Vec<Value>,
        reason: Option<String>,
        status: String,
        answer: Option<Value>,
    },
    Note {
        text: String,
    },
    /// `result`: done, stopped, interrupted (to read a waiting message at once), failed. `ms`: the agent's own time, without what it waited for the user.
    Turn {
        ms: i64,
        result: String,
        error: Option<String>,
    },
}

impl Body {
    /// About how much memory what the agent said here takes.
    pub fn size(&self) -> usize {
        match self {
            Body::Text { text, .. } => text.len(),
            Body::Tool { name, input, output, .. } => name.len() + size(input) + output.len(),
            Body::Ask { tool, input, rules, .. } => tool.len() + size(input) + rules.iter().map(size).sum::<usize>(),
            Body::User { .. } | Body::Note { .. } | Body::Turn { .. } => 0,
        }
    }
}

/// Small values take far more room in memory than as text.
fn size(value: &Value) -> usize {
    const ONE: usize = 100;
    ONE + match value {
        Value::String(s) => s.len(),
        Value::Array(a) => a.iter().map(size).sum(),
        Value::Object(o) => o.iter().map(|(k, v)| ONE + k.len() + size(v)).sum(),
        _ => 0,
    }
}

/// A picture on its way to the agent.
pub struct Image {
    pub media: String,
    pub bytes: Vec<u8>,
}

/// Cuts long strings inside a value, so one huge file does not make a thread heavy.
pub fn clip(value: &Value, max: usize) -> Value {
    match value {
        Value::String(s) => Value::String(clip_str(s, max)),
        Value::Array(a) => Value::Array(a.iter().map(|v| clip(v, max)).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), clip(v, max))).collect()),
        other => other.clone(),
    }
}

pub fn clip_str(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… ({} more characters)", &s[..end], s[end..].chars().count())
}

/// A reply as the window shows it, without its marks for bold and code. A star used as a sign stays, as in 2 * 3 or a*b.
/// `unmarked` in app/src/lib/words.ts must do the same, or a search opens the thread at the wrong place.
pub fn unmarked(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['*', '`']) {
        shown.push_str(&rest[..at]);
        let stars = rest[at..].bytes().take_while(|b| *b == b'*').count();
        let after = &rest[at + stars.max(1)..];
        let (left, right) = (text[..text.len() - rest.len() + at].chars().next_back(), after.chars().next());
        let apart = left.is_none_or(char::is_whitespace) && right.is_none_or(char::is_whitespace);
        let within = stars == 1 && left.is_some_and(char::is_alphanumeric) && right.is_some_and(char::is_alphanumeric);
        if stars > 0 && (apart || within) {
            shown.push_str(&rest[at..at + stars]);
        }
        rest = after;
    }
    shown + rest
}

/// The question a text ends with, if it does.
pub fn last_question(text: &str) -> Option<String> {
    let plain = text.replace(['*', '`'], "");
    let last = plain.trim().lines().last()?.trim();
    if !last.ends_with('?') {
        return None;
    }
    let start = last[..last.len() - 1].rfind(['.', '!', '?', ':']).map_or(0, |i| i + 1);
    Some(clip_str(last[start..].trim_start_matches([' ', '-', '_']), 200))
}

/// The first line of a message, short enough for the list.
pub fn title_of(text: &str) -> String {
    const LONG: usize = 70;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("New thread");
    let first = line.split_inclusive(". ").next().unwrap_or(line).trim_end();
    let first = if first.chars().count() < 12 { line } else { first.trim_end_matches('.') };
    if first.chars().count() <= LONG {
        return first.into();
    }
    let cut: String = first.chars().take(LONG).collect();
    let whole_words = cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words);
    format!("{whole_words}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clips_on_a_whole_letter() {
        assert_eq!(clip_str("åäöåäö", 3), "å\n… (5 more characters)");
        assert_eq!(clip_str("kort", 10), "kort");
    }

    #[test]
    fn finds_the_question_at_the_end() {
        assert_eq!(last_question("Klart.\n\nTesterna går igenom. Vill du **byta** färg?").as_deref(), Some("Vill du byta färg?"));
        assert_eq!(last_question("Vad är det? Jo, en knapp."), None);
        assert_eq!(last_question(""), None);
    }

    #[test]
    fn marks_for_bold_and_code_are_not_shown() {
        // The same pairs are in app/src/lib/words.test.ts.
        for (raw, shown) in [
            ("says **Pay** in `cart.ts` now", "says Pay in cart.ts now"),
            ("*Pay*, **P**ay and ***Pay***", "Pay, Pay and Pay"),
            ("* 2 * 3, 2 ** 3 and a*b", "* 2 * 3, 2 ** 3 and a*b"),
            ("```ts\nå\n```", "ts\nå\n"),
            ("**å**", "å"),
            ("", ""),
        ] {
            assert_eq!(unmarked(raw), shown);
        }
    }

    #[test]
    fn title_is_the_first_real_line() {
        assert_eq!(title_of("\n\n  Hej du \nmer"), "Hej du");
        assert_eq!(title_of("   "), "New thread");
        assert_eq!(title_of("Lägg till en rabatt i kassan. Gör det på en egen gren."), "Lägg till en rabatt i kassan");
        assert_eq!(title_of("Hej. Kan du titta på felet?"), "Hej. Kan du titta på felet?");
        assert_eq!(title_of(&"ordet ".repeat(30)), format!("{}…", "ordet ".repeat(11).trim_end()));
    }
}
