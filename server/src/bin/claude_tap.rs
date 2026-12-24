//! Stands between Styr and the real Claude Code in server/tests/real_claude, and keeps a copy of every line it says. What it
//! was started with is the first line. `STYR_TAP_REAL` is the program and `STYR_TAP_TO` the folder for the copies.
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

fn main() {
    let set = |name| std::env::var_os(name).unwrap_or_else(|| panic!("{name} is not set"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let copy = std::path::PathBuf::from(set("STYR_TAP_TO")).join(format!("{}.jsonl", std::process::id()));
    let mut copy = std::fs::File::create(copy).expect("a file for the copy");
    writeln!(copy, "{}", serde_json::json!({ "type": "started", "args": args })).expect("the copy");
    // Its input and errors are Styr's own pipes, so it hears and ends as it would without this program.
    let mut real = Command::new(set("STYR_TAP_REAL")).args(args).stdout(Stdio::piped()).spawn().expect("Claude Code starts");
    let (mut said, mut out) = (BufReader::new(real.stdout.take().expect("its output")), std::io::stdout());
    let mut line = vec![];
    while said.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
        copy.write_all(&line).expect("the copy");
        if out.write_all(&line).and_then(|()| out.flush()).is_err() {
            break;
        }
        line.clear();
    }
    // Closed first, so one that is still writing ends instead of waiting for a reader.
    drop(said);
    let code = real.wait().ok().and_then(|status| status.code());
    std::process::exit(code.unwrap_or(1));
}
