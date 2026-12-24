//! Keeps a thread to one separate copy of its folder. The agent makes the copy as it starts, but tells where it is only when it
//! reads the first message. A start that was cut off in between is found again here, or nothing is started at all.
use crate::threads::run;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long the next start waits for the agent before it to be gone.
pub(crate) const ENDING: Duration = Duration::from_secs(3);

/// How far a thread has come with its copy, saved before each step. A thread without it is from a version that did not say.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Copying {
    /// Nothing has been started, so nothing with the name of the copy can be ours.
    Planned,
    /// An agent may have been started, but not known which.
    Starting,
    /// This process was started to make it.
    Started(u32),
}

/// The name asked for: the random end of the thread's id. Short, since Windows has little room for paths. Should another thread
/// ever have the same, the first start finds it taken.
pub fn name(thread: &str) -> String {
    format!("styr-{}", thread.rsplit('-').next().unwrap_or(thread))
}

/// Whether the separate copies stay inside their project, for a folder that is in one or, with `making`, is to get one. A link
/// on the way there could lead the agent and Git anywhere, also to where the user trusts something else. Only looks.
pub fn stays_inside(folder: &str, making: bool) -> Result<()> {
    if crate::ssh::parse(folder)?.is_some() {
        return Ok(());
    }
    let folder = Path::new(folder);
    if making {
        holds_copies(folder)?;
    }
    // A copy can be a project with copies of its own, so every one on the way counts.
    for copies in folder.ancestors().skip(1).filter(|a| copy_root(a)) {
        let Some(project) = copies.parent().and_then(Path::parent) else { continue };
        let real = holds_copies(project)?;
        // One that is gone is told about when its trust is checked.
        if folder.canonicalize().is_ok_and(|f| !f.starts_with(&real)) {
            bail!(outside(folder));
        }
    }
    Ok(())
}

/// Recognize the two fixed names even when a Windows agent reports different capitalization.
fn copy_root(path: &Path) -> bool {
    #[cfg(windows)]
    {
        path.file_name().is_some_and(|s| s.eq_ignore_ascii_case("worktrees"))
            && path.parent().and_then(Path::file_name).is_some_and(|s| s.eq_ignore_ascii_case(".claude"))
    }
    #[cfg(not(windows))]
    path.ends_with(".claude/worktrees")
}

/// The real folder of a project whose copies would lie inside it. What is not there yet is made there.
fn holds_copies(project: &Path) -> Result<PathBuf> {
    let real = project.canonicalize().with_context(|| format!("Folder not found: {}", project.display()))?;
    let settings = project.join(".claude");
    for at in [settings.clone(), settings.join("worktrees")] {
        if !there(&at)? {
            break;
        }
        // A link to nothing has no real folder, but could get one at any time.
        ensure!(at.canonicalize().is_ok_and(|to| to.starts_with(&real)), outside(&at));
    }
    Ok(real)
}

fn outside(at: &Path) -> String {
    format!(
        "Nothing was started. A link leads outside this project, or to nothing: {}. Separate copies must stay inside the project. \
         Check the link, or start a new thread without a separate copy.",
        at.display()
    )
}

/// The copy an earlier start left, or None when it never came to that and one can be made. An error means that neither is
/// certain. Only looks, and never changes anything. `identity` is which project the thread was made in, when that is known.
pub async fn left(project: &str, name: &str, copying: Option<Copying>, identity: Option<&str>) -> Result<Option<PathBuf>> {
    let copies = Path::new(project).join(".claude").join("worktrees");
    let place = copies.join(name);
    is_own(project, name, identity)?;
    let found = match copying {
        Some(Copying::Started(pid)) => match ended(pid).await {
            Ok(()) => match look(project, &place, name, true).await {
                // It may be in the project that was here then.
                Ok(None) if identity.is_none() => Err(anyhow::anyhow!(
                    "There is no separate copy here, and Styr cannot be sure that this is still the project this thread was started in."
                )),
                found => found,
            },
            Err(why) => Err(why),
        },
        Some(Copying::Planned) => look(project, &place, name, false).await,
        Some(Copying::Starting) => Err(anyhow::anyhow!("Styr cannot be sure that the agent from the interrupted start has ended.")),
        None => Err(anyhow::anyhow!("Styr cannot be sure which separate copy an older version of it started for this thread.")),
    };
    // Waiting and looking take a while.
    is_own(project, name, identity)?;
    // The older version let the agent choose the name.
    let place = if copying.is_none() { &copies } else { &place };
    found.map_err(|why| {
        anyhow::anyhow!(
            "Nothing was started or removed. {why:#} Look for earlier work in {}. To start over, use a new thread in the project.",
            place.display()
        )
    })
}

/// Another project at the same path says nothing about what was started, not even when it is a copy with everything in it.
fn is_own(project: &str, name: &str, identity: Option<&str>) -> Result<()> {
    ensure!(
        identity.is_none_or(|own| crate::identity::of(project).as_deref() == Some(own)),
        "Nothing was started or removed. This is not the project this thread was started in: {project}. That one was moved or \
         replaced, and earlier work may be in its .claude/worktrees/{name}. Put it back and send again, or use a new thread."
    );
    Ok(())
}

/// `started` is whether an agent ever was, and has ended.
async fn look(project: &str, place: &Path, name: &str, started: bool) -> Result<Option<PathBuf>> {
    const UNSURE: &str = "Styr cannot be sure that what is there is this thread's own separate copy.";
    let record = Path::new(project).join(".git").join("worktrees").join(name);
    let branch = format!("refs/heads/worktree-{name}");
    let taken = run(project, "git", &["for-each-ref", "--format=%(refname)", &branch]).await.context(UNSURE)?;
    if !there(place)? && !there(&record)? && taken.is_empty() {
        return Ok(None);
    }
    // Whatever was there before the first start is somebody else's.
    ensure!(started, UNSURE);
    // A link could lead anywhere.
    ensure!(std::fs::symlink_metadata(place).is_ok_and(|m| m.is_dir()), UNSURE);
    ensure!(points_to(place, &record).unwrap_or(false), UNSURE);
    let list = run(project, "git", &["worktree", "list", "--porcelain"]).await.context(UNSURE)?;
    let list = list.replace("\r\n", "\n");
    let ours = list.split("\n\n").find(|one| {
        let path = one.lines().find_map(|l| l.strip_prefix("worktree "));
        path.is_some_and(|p| same(Path::new(p), place).unwrap_or(false))
    });
    let ours = ours.context(UNSURE)?;
    ensure!(ours.lines().any(|l| l.strip_prefix("branch ") == Some(&branch)), UNSURE);
    // Git writes the index when every file is in place, and holds a lock until then.
    let whole = there(&record.join("index"))? && !there(&record.join("index.lock"))? && !ours.lines().any(|l| l == "locked initializing");
    ensure!(whole, "The separate copy was not finished. Do not work in it, since missing files would count as deleted.");
    Ok(Some(place.into()))
}

/// Whether a thread's folder is the copy or lies in it.
pub fn inside(folder: &str, copy: &Path) -> bool {
    Path::new(folder).canonicalize().is_ok_and(|f| copy.canonicalize().is_ok_and(|c| f.starts_with(c)))
}

fn there(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| format!("Styr cannot be sure what is in {}:", path.display())),
    }
}

fn same(a: &Path, b: &Path) -> std::io::Result<bool> {
    Ok(a.canonicalize()? == b.canonicalize()?)
}

/// Whether the folder says itself that it belongs to this record of the project.
fn points_to(place: &Path, record: &Path) -> std::io::Result<bool> {
    let said = std::fs::read_to_string(place.join(".git"))?;
    let Some(to) = said.trim().strip_prefix("gitdir: ") else { return Ok(false) };
    same(&place.join(to), record)
}

/// Waits a moment for an agent and what it started to be gone.
async fn ended(pid: u32) -> Result<()> {
    let since = Instant::now();
    while running(pid).await.context("Styr cannot be sure that the agent from the interrupted start has ended.")? {
        ensure!(
            since.elapsed() < ENDING,
            "The agent from the interrupted start may still be running. Wait until it has ended and send again."
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

/// None when it cannot be told. A new process with an old number counts as running: better to wait than to have two in one copy.
#[cfg(unix)]
async fn running(pid: u32) -> Option<bool> {
    // Every agent leads a process group of its own. One that has ended but is not yet cleaned up is a Z.
    let all = run(".", "ps", &["-A", "-o", "pgid=", "-o", "stat="]).await.filter(|all| !all.is_empty())?;
    let pid = pid.to_string();
    Some(all.lines().any(|l| {
        let mut words = l.split_whitespace();
        words.next() == Some(&pid) && !words.next().is_some_and(|state| state.starts_with('Z'))
    }))
}

#[cfg(windows)]
async fn running(pid: u32) -> Option<bool> {
    let found = run(".", "tasklist", &["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"]).await?;
    Some(found.contains(&format!("\"{pid}\"")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tells_a_running_agent_from_one_that_has_ended() {
        let mut cmd = if cfg!(windows) { std::process::Command::new("ping") } else { std::process::Command::new("sleep") };
        cmd.args(if cfg!(windows) { &["-n", "30", "127.0.0.1"][..] } else { &["30"][..] }).stdout(std::process::Stdio::null());
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        let mut child = cmd.spawn().expect("a process");
        assert_eq!(running(child.id()).await, Some(true));
        child.kill().expect("kill");
        #[cfg(unix)]
        assert_eq!(running(child.id()).await, Some(false), "not yet cleaned up");
        child.wait().expect("wait");
        assert_eq!(running(child.id()).await, Some(false));
    }
}
