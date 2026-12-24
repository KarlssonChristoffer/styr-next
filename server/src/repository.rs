//! Which repositories a folder belongs to, as its Git remotes say. What a command prints is no proof of that.

/// The address of a pull request, written anew, when it is in one of the repositories in what `git remote -v` answered.
pub(crate) fn own_pull_request(remotes: &str, url: &str) -> Option<String> {
    let parts: Vec<&str> = url.strip_prefix("https://")?.split('/').collect();
    let &[host, owner, name, "pull", number] = parts.as_slice() else { return None };
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let asked = format!("{host}/{owner}/{name}").to_ascii_lowercase();
    // Each line is a name, a tab, the address and what it is used for.
    let address = |line: &str| Some(line.split_once('\t')?.1.split(" (").next()?.trim().to_string());
    let own = remotes.lines().filter_map(address).any(|remote| repository(&remote).as_ref() == Some(&asked));
    own.then(|| format!("https://{host}/{owner}/{name}/pull/{number}"))
}

/// `host/owner/name` in small letters, for the ways Git writes an address on a server.
fn repository(remote: &str) -> Option<String> {
    let (server, path) = match remote.split_once("://") {
        Some(("https" | "http" | "ssh" | "git" | "git+ssh", rest)) => rest.split_once('/')?,
        Some(_) => return None,
        // user@host:owner/name
        None => remote.split_once(':')?,
    };
    let host = server.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    // GitHub's other door, for networks that only let the port for web pages through.
    let host = if host == "ssh.github.com" { "github.com" } else { &host };
    let path = path.trim_matches('/').to_ascii_lowercase();
    let (owner, name) = path.strip_suffix(".git").unwrap_or(&path).split_once('/')?;
    let plain = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    [host, owner, name].into_iter().all(plain).then(|| format!("{host}/{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_to_write_a_remote_is_the_same_repository() {
        for remote in [
            "https://github.com/a/b",
            "https://user:key@GitHub.com/A/b.git/",
            "git@github.com:a/b.git",
            "github.com:a/b",
            "ssh://git@github.com/a/b.git",
            "ssh://git@ssh.github.com:443/a/b.git",
            "git://github.com/a/b.git",
        ] {
            assert_eq!(repository(remote).as_deref(), Some("github.com/a/b"), "{remote}");
        }
        for remote in ["/srv/git/a/b.git", "file:///srv/a/b", "C:\\dev\\b", "../b", "https://github.com/a", "https://github.com/a/b/c", ""]
        {
            assert_eq!(repository(remote), None, "{remote}");
        }
    }

    #[test]
    fn only_an_address_in_a_remotes_repository_is_the_projects_own() {
        let remotes = "fork\tgit@github.com:me/b.git (fetch)\nfork\tgit@github.com:me/b.git (push)\n\
                       origin\thttps://code.example.com/team/app.git (fetch) [blob:none]\n";
        for own in ["https://github.com/me/b/pull/1", "https://code.example.com/team/app/pull/20"] {
            assert_eq!(own_pull_request(remotes, own).as_deref(), Some(own));
            assert_eq!(own_pull_request("", own), None);
        }
        for other in [
            "https://outside.example/me/b/pull/1",
            "https://github.com/team/app/pull/1",
            "https://code.example.com/me/b/pull/1",
            "https://github.com@outside.example/me/b/pull/1",
            "https://github.com:1/me/b/pull/1",
            "https://github.com/me/b/pull/1/files",
            "https://github.com/me/b/pull/1?x",
            "https://github.com/me/b/pull/",
            "http://github.com/me/b/pull/1",
        ] {
            assert_eq!(own_pull_request(remotes, other), None, "{other}");
        }
    }
}
