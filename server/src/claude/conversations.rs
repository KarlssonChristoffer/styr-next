//! Finds conversations Claude Code has had in a folder, by looking in its own files. Only looks, and keeps nothing.
//!
//! Documented (code.claude.com/docs/en/sessions): a conversation is `projects/<folder>/<id>.jsonl` under `~/.claude` or
//! `CLAUDE_CONFIG_DIR`, `<folder>` is the path with everything but letters and digits as `-`, and one over 200 characters is cut there
//! and gets a hash. There is no documented command that lists them, and what is in the files is Claude Code's own business. So every
//! field below is an assumption: what does not look as expected is skipped, and never told as something else.
use crate::trust;
use serde::Serialize;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How many are told, and how many files are opened to find them.
const TOLD: usize = 50;
const OPENED: usize = 1000;
/// How much of a file is read for its first words, and from its end for its latest entry.
const HEAD: u64 = 512 * 1024;
const TAIL: u64 = 1024 * 1024;
const WORDS: usize = 160;
/// The longest name of a folder that is not cut.
const LONG_NAME: usize = 200;

#[derive(Serialize, Debug, PartialEq)]
pub struct Conversation {
    pub id: String,
    /// The beginning of what the user first wrote. None when it could not be found.
    pub words: Option<String>,
    pub started: Option<i64>,
    pub updated: i64,
}

/// Where Claude Code keeps its things, for this server and the agents it starts.
pub fn home() -> Option<PathBuf> {
    let set = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    set.or_else(|| std::env::home_dir().map(|h| h.join(".claude")))
}

fn name(folder: &str) -> String {
    // It counts as JavaScript does, so a sign outside the first 65,536 becomes two.
    folder.encode_utf16().map(|c| char::from_u32(c.into()).filter(char::is_ascii_alphanumeric).unwrap_or('-')).collect()
}

/// Where the conversations of a folder can be. Two folders can share one, so each conversation also has to say where it was.
fn places(home: &Path, folder: &str) -> Vec<PathBuf> {
    let projects = home.join("projects");
    let real = std::fs::canonicalize(folder).ok().and_then(|p| p.to_str().map(String::from));
    // Windows writes a share as \\?\UNC\server\share.
    let real = real.map(|r| r.strip_prefix(r"\\?\UNC\").map(|r| format!(r"\\{r}")).unwrap_or_else(|| r.trim_start_matches(r"\\?\").into()));
    let mut found: Vec<PathBuf> = vec![];
    for name in real.iter().map(String::as_str).chain([folder]).map(name) {
        if name.len() <= LONG_NAME {
            found.push(projects.join(name));
            continue;
        }
        // How the hash is made is not documented.
        let cut = format!("{}-", &name[..LONG_NAME]);
        let all = std::fs::read_dir(&projects).into_iter().flatten().flatten();
        found.extend(all.filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(&cut))).map(|e| e.path()));
    }
    // Set for this server, it is set for its agents too. It counts only together with a folder of one's own.
    if std::env::var_os("CLAUDE_CONFIG_DIR").is_some_and(|d| !d.is_empty())
        && let Some(own) = std::env::var("CLAUDE_CODE_PROJECT_DIR_NAME").ok().filter(|n| !n.is_empty() && *n == name(n).replace('_', "-"))
    {
        found.push(projects.join(own));
    }
    let mut seen = std::collections::HashSet::new();
    // A link could lead to the conversations of any folder, or to files that are none.
    found.retain(|p| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));
    // A disk that takes A for a would give the same one twice.
    found.retain(|p| seen.insert(p.canonicalize().unwrap_or_else(|_| p.clone())));
    found
}

/// The conversations of a folder, latest first, and whether there are more. Asks before each file if anyone still waits.
pub fn list(home: &Path, folder: &str, wanted: &dyn Fn() -> bool) -> (Vec<Conversation>, bool) {
    let mut files: Vec<(i64, String, PathBuf)> = vec![];
    for entry in places(home, folder).iter().filter_map(|p| std::fs::read_dir(p).ok()).flatten().flatten() {
        let Some(id) = entry.file_name().to_str().and_then(|n| n.strip_suffix(".jsonl")).filter(|n| is_id(n)).map(String::from) else {
            continue;
        };
        // This does not follow a link, which could lead to any file.
        let Ok(about) = entry.metadata() else { continue };
        if about.is_file() && about.len() > 0 {
            files.push((about.modified().map_or(0, millis), id, entry.path()));
        }
    }
    files.sort_unstable_by(|a, b| b.cmp(a));
    let mut told: Vec<Conversation> = vec![];
    for (opened, (updated, id, path)) in files.into_iter().enumerate() {
        if told.len() == TOLD || opened == OPENED || !wanted() {
            return (told, true);
        }
        if let Some((words, started)) = beginning(&path, folder)
            && told.iter().all(|c| !same(&c.id, &id))
        {
            told.push(Conversation { id, words, started, updated });
        }
    }
    (told, false)
}

/// Whether this conversation was had in this folder.
pub fn is_in(home: &Path, folder: &str, id: &str) -> bool {
    is_id(id) && places(home, folder).iter().any(|p| regular(&file(p, id)) && beginning(&file(p, id), folder).is_some())
}

/// The size and time of a conversation's file, to tell cheaply that nothing was added.
pub type Stamp = (u64, SystemTime);

/// The end of a conversation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Latest {
    /// When something was last said.
    pub said: i64,
    /// The same, for what does not say that it came from a program. Styr's agent is one, a terminal is not.
    pub typed: Option<i64>,
    /// Whether anything says that it came from a program. Without that `typed` proves nothing: Styr's agent may not say it.
    pub marked: bool,
    pub stamp: Stamp,
}

/// None when it cannot be told, or when the file still has the stamp given.
pub fn latest(home: &Path, folder: &str, id: &str, known: Option<Stamp>) -> Option<Latest> {
    // Goes into a path. The ids of Claude Code are UUIDs, and so is every one a user can choose.
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let path = places(home, folder).iter().map(|p| file(p, id)).find(|f| regular(f))?;
    let mut file = std::fs::File::open(path).ok()?;
    let about = file.metadata().ok()?;
    let stamp = (about.len(), about.modified().ok()?);
    if known == Some(stamp) {
        return None;
    }
    let from = about.len().saturating_sub(TAIL);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut end = vec![];
    file.take(TAIL).read_to_end(&mut end).ok()?;
    // Reading from the middle begins in the middle of an entry, which is then not whole.
    let entries = end.split(|b| *b == b'\n').skip(usize::from(from > 0)).filter_map(|l| serde_json::from_slice::<Value>(l).ok());
    let said = entries.filter(|e| {
        let answer = e["type"] == "assistant" && e["isSidechain"] != true && e["message"]["model"] != "<synthetic>";
        answer || words(e).is_some()
    });
    let mut found = Latest { said: i64::MIN, typed: None, marked: false, stamp };
    for (at, entry) in said.filter_map(|e| Some((time(e["timestamp"].as_str()?)?, e))) {
        found.said = found.said.max(at);
        if program(&entry) {
            found.marked = true;
        } else {
            found.typed = found.typed.max(Some(at));
        }
    }
    (found.said != i64::MIN).then_some(found)
}

fn file(place: &Path, id: &str) -> PathBuf {
    place.join(format!("{id}.jsonl"))
}

fn regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
}

/// Whether two ids are one conversation. A disk can take A for a.
pub fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn program(entry: &Value) -> bool {
    entry["entrypoint"].as_str().is_some_and(|e| e.starts_with("sdk"))
}

pub fn is_id(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()
}

/// What the user first wrote and when. None when it is not a conversation the user had in this folder.
fn beginning(path: &Path, folder: &str) -> Option<(Option<String>, Option<i64>)> {
    let mut input = BufReader::new(std::fs::File::open(path).ok()?.take(HEAD));
    let (mut here, mut started, mut read, mut line) = (false, None, 0, vec![]);
    loop {
        line.clear();
        let got = input.read_until(b'\n', &mut line).ok()?;
        if got == 0 {
            break;
        }
        read += got as u64;
        let Ok(entry) = serde_json::from_slice::<Value>(&line) else { continue };
        // Programs have conversations too, and Claude Code leaves them out of its own list. Styr's are in Styr.
        if program(&entry) {
            return None;
        }
        if let (false, Some(cwd)) = (here, entry["cwd"].as_str()) {
            // Where it began. A folder with almost the same name can share the place.
            here = cwd == folder || trust::name(cwd).is_some_and(|c| trust::name(folder) == Some(c));
            if !here {
                return None;
            }
        }
        started = started.or_else(|| time(entry["timestamp"].as_str()?));
        if let (true, Some(words)) = (here, words(&entry)) {
            return Some((Some(words), started));
        }
    }
    // Read to its end, nothing was ever said in it. Otherwise it can come later.
    (here && read == HEAD).then_some((None, started))
}

/// What the user wrote in an entry, on one line and cut. None for everything Claude Code writes as the user.
fn words(entry: &Value) -> Option<String> {
    const NOT_WRITTEN: [&str; 7] =
        ["<command-", "<local-command", "<system-reminder", "<bash-", "<ide_", "<task-notification", "[Request interrupted"];
    if entry["type"] != "user" || ["isMeta", "isSidechain", "isCompactSummary"].iter().any(|k| entry[*k] == true) {
        return None;
    }
    let content = &entry["message"]["content"];
    let parts = content.as_array().into_iter().flatten().filter(|p| p["type"] == "text").filter_map(|p| p["text"].as_str());
    let mut texts = content.as_str().into_iter().chain(parts).map(str::trim);
    let text = texts.find(|t| !t.is_empty() && !NOT_WRITTEN.iter().any(|n| t.starts_with(n)))?;
    let line: String = text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let cut: String = line.chars().take(WORDS).collect();
    Some(if cut.len() < line.len() { cut + "…" } else { cut })
}

fn millis(at: SystemTime) -> i64 {
    at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Reads a time like 2026-01-02T03:04:05.678Z.
fn time(text: &str) -> Option<i64> {
    let (date, clock) = text.strip_suffix('Z')?.split_once('T')?;
    let digits = |t: &str| t.bytes().all(|b| b.is_ascii_digit()).then(|| t.parse::<i64>().ok()).flatten();
    let mut date = date.split('-').map(digits);
    let (year, month, day) = (date.next()??, date.next()??, date.next()??);
    let (clock, part) = clock.split_once('.').unwrap_or((clock, "0"));
    let mut clock = clock.split(':').map(digits);
    let (hour, minute, second) = (clock.next()??, clock.next()??, clock.next()??);
    if !(1970..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    // Days since 1970, counting years from March so that a leap day comes last.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + day - 1 - 719_468;
    let part = digits(&format!("{part:0<3}").chars().take(3).collect::<String>())?;
    Some((((days * 24 + hour) * 60 + minute) * 60 + second) * 1000 + part)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "11111111-1111-4111-8111-111111111111";
    const AT: &str = "2026-01-02T03:04:05.678Z";

    struct Made {
        dir: tempfile::TempDir,
        folder: String,
    }

    impl Made {
        fn new(project: &str) -> Self {
            let dir = tempfile::tempdir().expect("a folder");
            let folder = dir.path().canonicalize().expect("real").join(project);
            std::fs::create_dir_all(&folder).expect("a project");
            let folder = folder.to_str().expect("text").trim_start_matches(r"\\?\").to_string();
            Self { dir, folder }
        }

        fn home(&self) -> PathBuf {
            self.dir.path().join("claude")
        }

        fn write(&self, id: &str, text: impl AsRef<[u8]>) -> PathBuf {
            let mut name = name(&self.folder);
            if name.len() > LONG_NAME {
                name = format!("{}-1abcd", &name[..LONG_NAME]);
            }
            let place = self.home().join("projects").join(name);
            std::fs::create_dir_all(&place).expect("a place");
            std::fs::write(file(&place, id), text).expect("a conversation");
            file(&place, id)
        }

        fn user(&self, content: Value) -> String {
            json!({ "type": "user", "cwd": self.folder, "timestamp": AT, "message": { "content": content } }).to_string() + "\n"
        }

        fn told(&self) -> Vec<Conversation> {
            list(&self.home(), &self.folder, &|| true).0
        }
    }

    #[test]
    fn a_folder_is_written_as_documented() {
        assert_eq!(name("/Users/me/proj"), "-Users-me-proj");
        assert_eq!(name(r"C:\Users\Åsa Öberg\it's"), "C--Users--sa--berg-it-s");
        assert_eq!(name("/a/😀"), "-a---");
    }

    #[test]
    fn times_are_read_and_nothing_else() {
        assert_eq!(time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(time("2024-02-29T23:59:59.5Z"), Some(1_709_251_199_500));
        assert_eq!(time(AT), Some(1_767_323_045_678));
        for bad in ["", "Z", "2026-01-02", "2026-13-02T03:04:05Z", "2026-01-02T03:04:05+01:00", "+026-01-02T03:04:05Z", "åäöTåäöZ"] {
            assert_eq!(time(bad), None, "{bad}");
        }
    }

    #[test]
    fn odd_names_are_found_and_long_ones_too() {
        let long = format!("{}/{}", "x".repeat(150), "å ".repeat(60).trim_end());
        for project in ["Åsa's \"best\" project", "a  b", "-rf", "$HOME;`x`", "emoji 😀", &long] {
            if cfg!(windows) && project.contains(['"', '/']) {
                continue;
            }
            let made = Made::new(project);
            made.write(ID, made.user(json!("hello")));
            assert_eq!(made.told().len(), 1, "{project}");
            assert!(is_in(&made.home(), &made.folder, ID), "{project}");
        }
    }

    #[test]
    fn damaged_and_unknown_files_are_left_out() {
        let made = Made::new("project");
        let id = |n: u32| format!("{n:08}-1111-4111-8111-111111111111");
        made.write(&id(1), "");
        made.write(&id(2), "not json\n{\"cwd\":");
        made.write(&id(3), [0xff, 0xfe, 0x00, b'\n']);
        made.write(&id(4), "[]\n7\nnull\n{\"type\":\"user\"}\n");
        made.write(&id(5), json!({ "type": "user", "cwd": 7, "message": [] }).to_string());
        made.write(&id(6), made.user(json!("elsewhere")).replace(&made.folder.replace('\\', "\\\\"), "/somewhere/else"));
        made.write(&id(7), made.user(json!("<command-name>/exit</command-name>")));
        made.write(&id(8), made.user(json!("a program")).replacen('{', "{\"entrypoint\":\"sdk-cli\",", 1));
        made.write("agent-1234", made.user(json!("a helper")));
        assert_eq!(made.told(), []);
        // Damage before and after leaves what is whole.
        made.write(&id(9), format!("{{ damaged\n{}\u{0}\u{0}", made.user(json!([{ "type": "text", "text": " Hej\n\tdu\u{1b}[2J " }]))));
        let told = made.told();
        assert_eq!((told.len(), told[0].words.as_deref(), told[0].started), (1, Some("Hej du [2J"), time(AT)));
    }

    #[test]
    fn a_huge_first_message_is_told_without_its_words() {
        let made = Made::new("project");
        let about = json!({ "type": "attachment", "cwd": made.folder, "timestamp": AT }).to_string() + "\n";
        made.write(ID, about + &made.user(json!("x".repeat(HEAD as usize))));
        assert_eq!((made.told().len(), made.told()[0].words.as_deref()), (1, None));
        made.write(ID, made.user(json!("å".repeat(1000))));
        assert_eq!(made.told()[0].words.as_ref().map(|w| w.chars().count()), Some(WORDS + 1));
    }

    #[test]
    fn thousands_are_not_all_read() {
        let made = Made::new("project");
        for n in 0..3000 {
            made.write(&format!("{n:08}-1111-4111-8111-111111111111"), made.user(json!(format!("number {n}"))));
        }
        let newest = made.write(ID, made.user(json!("the newest")));
        let soon = SystemTime::now() + std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(newest).and_then(|f| f.set_modified(soon)).expect("a time");
        let (told, more) = list(&made.home(), &made.folder, &|| true);
        assert_eq!((told.len(), told[0].words.as_deref(), more), (TOLD, Some("the newest"), true));
        let asked = std::cell::Cell::new(0);
        let left = list(&made.home(), &made.folder, &|| {
            asked.set(asked.get() + 1);
            asked.get() < 3
        });
        assert_eq!((left.0.len(), left.1), (2, true), "nobody waited for the rest");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let made = Made::new("project");
        let real = made.write(ID, made.user(json!("hello")));
        let moved = made.dir.path().join("elsewhere");
        std::fs::rename(&real, &moved).expect("a move");
        std::os::unix::fs::symlink(&moved, &real).expect("a link");
        assert_eq!(made.told(), []);
        assert!(!is_in(&made.home(), &made.folder, ID) && latest(&made.home(), &made.folder, ID, None).is_none());
        // Nor is one in the place of the project's folder.
        std::fs::remove_file(&real).expect("no link");
        std::fs::rename(&moved, &real).expect("back");
        assert_eq!(made.told().len(), 1);
        let place = real.parent().expect("a place");
        let away = made.dir.path().join("away");
        std::fs::rename(place, &away).expect("a move");
        std::os::unix::fs::symlink(&away, place).expect("a link");
        assert_eq!(made.told(), []);
        assert!(!is_in(&made.home(), &made.folder, ID) && latest(&made.home(), &made.folder, ID, None).is_none());
    }

    #[test]
    fn the_latest_words_are_found_from_the_end() {
        let made = Made::new("project");
        let get = |known| latest(&made.home(), &made.folder, ID, known);
        assert_eq!(get(None), None);
        let answer = |at: &str, more: Value| {
            let mut entry = json!({ "type": "assistant", "timestamp": at, "message": { "content": [] } });
            for (key, value) in more.as_object().into_iter().flatten() {
                entry[key] = value.clone();
            }
            entry.to_string() + "\n"
        };
        let mut talk = made.user(json!("hello")) + &"x".repeat(TAIL as usize) + "\n";
        talk += &answer("2026-01-02T04:00:00Z", json!({}));
        talk += &answer("2026-01-02T05:00:00Z", json!({ "isSidechain": true }));
        talk += &answer("2026-01-02T05:00:00Z", json!({ "message": { "model": "<synthetic>" } }));
        talk += &made.user(json!([{ "type": "tool_result", "content": "ok" }])).replace(AT, "2026-01-02T05:00:00Z");
        talk += "{\"type\":\"assistant\",\"timestamp\":\"2026-01-02T06";
        made.write(ID, &talk);
        let found = get(None).expect("the latest");
        assert_eq!((Some(found.said), found.typed, found.marked), (time("2026-01-02T04:00:00Z"), time("2026-01-02T04:00:00Z"), false));
        assert_eq!(get(Some(found.stamp)), None, "nothing was added");
        talk += &("\n".to_string() + &answer("2026-01-02T07:00:00Z", json!({ "entrypoint": "sdk-cli" })));
        made.write(ID, &talk);
        let found = get(None).expect("the latest");
        assert_eq!((Some(found.said), found.typed, found.marked), (time("2026-01-02T07:00:00Z"), time("2026-01-02T04:00:00Z"), true));
        for id in ["", "../x", "a/b", r"a\b"] {
            assert_eq!(latest(&made.home(), &made.folder, id, None), None, "{id}");
        }
    }
}
