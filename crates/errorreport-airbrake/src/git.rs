//! What `gobrake` finds about the git repository around the working directory.

use std::fs;
use std::io;
use std::path::Path;
use std::process::Command;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Value, json};

#[derive(Debug, Default)]
pub(crate) struct GitInfo {
    pub(crate) repository: String,
    pub(crate) revision: String,
    pub(crate) last_checkout: Option<Value>,
}

impl GitInfo {
    /// Empty outside of a repository.
    pub(crate) fn find(dir: &Path, program: &Path) -> Self {
        let Some(dir) = dir
            .ancestors()
            .take(10)
            .find(|dir| dir.join(".git").exists())
        else {
            return Self::default();
        };

        Self {
            repository: log_error("gitRepository", dir, repository(dir, program)),
            revision: log_error("gitRevision", dir, revision(dir)),
            last_checkout: log_error("gitLastCheckout", dir, last_checkout(dir).map(Some)),
        }
    }
}

fn log_error<T: Default>(what: &str, dir: &Path, result: io::Result<T>) -> T {
    result.unwrap_or_else(|err| {
        tracing::debug!(
            source = "airbrake",
            "{what} dir={} failed: {err}",
            dir.display()
        );
        T::default()
    })
}

fn trim_newline(s: &str) -> &str {
    let s = s.strip_suffix('\n').unwrap_or(s);
    s.strip_suffix('\r').unwrap_or(s)
}

fn repository(dir: &Path, program: &Path) -> io::Result<String> {
    let output = Command::new(program)
        .args(["remote", "get-url", "origin"])
        .current_dir(dir)
        .output()?;

    if !output.status.success() {
        return Err(io::Error::other(output.status.to_string()));
    }
    Ok(trim_newline(&String::from_utf8_lossy(&output.stdout)).to_owned())
}

fn revision(dir: &Path) -> io::Result<String> {
    let git = dir.join(".git");
    let head = fs::read_to_string(git.join("HEAD"))?;
    let head = trim_newline(&head);

    let Some(reference) = head.strip_prefix("ref: ") else {
        return Ok(head.to_owned());
    };

    if let Ok(revision) = fs::read_to_string(git.join(reference)) {
        return Ok(trim_newline(&revision).to_owned());
    }

    fs::read_to_string(git.join("packed-refs"))?
        .lines()
        .filter(|line| !line.starts_with(['#', '^']))
        .filter_map(|line| line.split_once(' '))
        .find(|(_, name)| *name == reference)
        .map(|(revision, _)| revision.to_owned())
        .ok_or_else(|| io::Error::other(format!("git revision for ref={reference:?} not found")))
}

fn last_checkout(dir: &Path) -> io::Result<Value> {
    let log = fs::read_to_string(dir.join(".git/logs/HEAD"))?;

    let line = log
        .lines()
        .rfind(|line| {
            ["\tclone: ", "\tpull: ", "\tcheckout: "]
                .iter()
                .any(|action| line.contains(action))
        })
        .ok_or_else(|| io::Error::other("no clone, pull, or checkout entries"))?;

    // The part after the tab can hold a URL with credentials, so it must not get
    // into an error.
    let (line, _) = line
        .split_once('\t')
        .ok_or_else(|| io::Error::other("tab not found"))?;

    parse_log_line(line).ok_or_else(|| io::Error::other(format!("can't parse {line:?}")))
}

/// `<old> <new> <name...> [<email>] <unix time> <zone>`
fn parse_log_line(line: &str) -> Option<Value> {
    let [_, revision, author @ .., time, _zone] = &line.split(' ').collect::<Vec<_>>()[..] else {
        return None;
    };

    let time = Timestamp::from_second(time.parse().ok()?).ok()?;
    let time = time.to_zoned_datetime(TimeZone::system());
    let time = if time.offset().is_zero() {
        time.timestamp().to_string()
    } else {
        time.strftime("%Y-%m-%dT%H:%M:%S%:z").to_string()
    };

    let (last, names) = author.split_last()?;
    let (email, names) = match last.strip_prefix('<').and_then(|s| s.strip_suffix('>')) {
        Some(email) if !email.is_empty() => (email, names),
        _ => ("", author),
    };

    Some(json!({
        "username": names.join(" "),
        "email": email,
        "revision": revision,
        "time": time,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_log_line() {
        let info =
            parse_log_line("0000 abcd Jane Q Doe <jane@example.com> 1700000000 +0200").unwrap();
        assert_eq!(info["username"], "Jane Q Doe");
        assert_eq!(info["email"], "jane@example.com");
        assert_eq!(info["revision"], "abcd");
        let time: Timestamp = info["time"].as_str().unwrap().parse().unwrap();
        assert_eq!(time.as_second(), 1_700_000_000);

        let info = parse_log_line("0 1 Jane 1700000000 +0200").unwrap();
        assert_eq!(
            (info["username"].as_str(), info["email"].as_str()),
            (Some("Jane"), Some(""))
        );

        assert!(parse_log_line("0 1 1700000000 +0200").is_none());
    }

    #[test]
    fn an_error_does_not_show_the_url_of_a_clone() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join(".git/logs");
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("HEAD"),
            "0 1 broken\tclone: from https://user:secret@example.com/r.git\n",
        )
        .unwrap();

        let err = last_checkout(dir.path()).unwrap_err().to_string();
        assert_eq!(err, r#"can't parse "0 1 broken""#);
    }

    #[test]
    fn reads_the_revision() {
        let dir = tempfile::tempdir().unwrap();
        let git = dir.path().join(".git");
        fs::create_dir_all(git.join("refs/heads")).unwrap();

        fs::write(git.join("HEAD"), "abc\n").unwrap();
        assert_eq!(revision(dir.path()).unwrap(), "abc");

        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert!(revision(dir.path()).is_err());

        fs::write(
            git.join("packed-refs"),
            "# pack\n1 refs/heads/x\n2 refs/heads/main\n^3\n",
        )
        .unwrap();
        assert_eq!(revision(dir.path()).unwrap(), "2");

        fs::write(git.join("refs/heads/main"), "4\r\n").unwrap();
        assert_eq!(revision(dir.path()).unwrap(), "4");
    }
}
