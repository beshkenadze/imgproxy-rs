use std::backtrace::Backtrace;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::OnceLock;

use http::Request;
use imgproxy_errorreport_common::{self as common, Frame, GOARCH, GOOS, Report, own_frames};
use serde_json::{Map, Value, json};

use crate::Config;
use crate::git::GitInfo;

pub(crate) const NOTIFIER_NAME: &str = "gobrake";
pub(crate) const NOTIFIER_VERSION: &str = "5.6.2";

/// `gobrake` sends the version of Go here.
pub(crate) const LANGUAGE: &str = "rust";

const FILTERED: &str = "[Filtered]";

/// The lines of source code around a frame, and the length of one.
const CODE_LINES: usize = 2;
const MAX_CODE_LINE: usize = 512;

/// Makes the notice that `gobrake` sends for an error.
pub(crate) struct NoticeBuilder {
    env: String,
    revision: String,
    hostname: String,
    pub(crate) root: Option<PathBuf>,
    /// Tests replace it.
    pub(crate) git_program: PathBuf,
    git: OnceLock<GitInfo>,
}

impl NoticeBuilder {
    pub(crate) fn new(config: &Config) -> Self {
        Self {
            env: config.env.clone(),
            revision: config.revision.clone(),
            hostname: common::hostname(),
            root: std::env::current_dir().ok(),
            git_program: "git".into(),
            git: OnceLock::new(),
        }
    }

    /// Blocks: resolves the stack, reads files and runs `git`.
    pub(crate) fn build(&self, report: &Report, stack: &Backtrace) -> Value {
        let frames = own_frames(stack);

        let mut context = self.default_context();
        context.insert("component".to_owned(), component(&frames).into());

        let mut env = Map::new();
        if let Some(req) = report.req.as_deref() {
            add_request(req, &mut context, &mut env);
        }

        for (key, value) in report.meta_json() {
            context.insert(key.to_lowercase().replace(' ', "-"), value);
        }

        self.filter(&mut context);
        for values in [&mut context, &mut env] {
            hide_secrets(values);
        }

        json!({
            "errors": [{
                "type": report.err.error_type(),
                "message": report.err.to_string(),
                "backtrace": frames.iter().map(frame).collect::<Vec<_>>(),
            }],
            "context": context,
            "environment": env,
            "session": {},
            "params": {},
        })
    }

    fn default_context(&self) -> Map<String, Value> {
        let mut context = Map::from_iter([
            (
                "notifier".to_owned(),
                json!({
                    "name": NOTIFIER_NAME,
                    "version": NOTIFIER_VERSION,
                    "url": "https://github.com/airbrake/gobrake",
                }),
            ),
            ("language".to_owned(), LANGUAGE.into()),
            ("os".to_owned(), GOOS.into()),
            ("architecture".to_owned(), GOARCH.into()),
            ("hostname".to_owned(), self.hostname.as_str().into()),
        ]);
        if let Some(root) = &self.root {
            context.insert("rootDirectory".to_owned(), root.to_string_lossy().into());
        }
        context
    }

    /// The filters that `gobrake` installs by default.
    fn filter(&self, context: &mut Map<String, Value>) {
        if !self.env.is_empty() {
            context.insert("environment".to_owned(), self.env.as_str().into());
        }
        if !self.revision.is_empty() {
            context.insert("revision".to_owned(), self.revision.as_str().into());
        }

        let Some(root) = &self.root else { return };
        let git = self
            .git
            .get_or_init(|| GitInfo::find(root, &self.git_program));

        for (key, value) in [("repository", &git.repository), ("revision", &git.revision)] {
            if !value.is_empty() && !context.contains_key(key) {
                context.insert(key.to_owned(), value.as_str().into());
            }
        }
        if let Some(checkout) = &git.last_checkout {
            context.insert("lastCheckout".to_owned(), checkout.clone());
        }
    }
}

/// The module of the innermost call outside of the runtime.
fn component(frames: &[Frame]) -> &str {
    frames
        .iter()
        .find(|frame| !frame.is_std())
        .map_or("", |frame| frame.split_function().0)
}

fn add_request(req: &Request<()>, context: &mut Map<String, Value>, env: &mut Map<String, Value>) {
    let headers = common::headers(req);
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|values| values.first())
            .filter(|value| !value.is_empty())
    };

    context.insert("url".to_owned(), req.uri().to_string().into());
    context.insert("httpMethod".to_owned(), req.method().as_str().into());
    if let Some(agent) = header("User-Agent") {
        context.insert("userAgent".to_owned(), agent.as_str().into());
    }

    let first = |s: &str, separator| s.split(separator).next().unwrap_or_default().to_owned();
    let addr = if let Some(forwarded) = header("X-Forwarded-For") {
        first(forwarded, ',')
    } else if let Some(ip) = header("X-Real-Ip") {
        ip.clone()
    } else {
        first(common::remote_addr(req).unwrap_or_default(), ':')
    };
    context.insert("userAddr".to_owned(), addr.into());

    for (name, values) in &headers {
        let value = match &values[..] {
            [value] => value.as_str().into(),
            values => values.into(),
        };
        env.insert(name.clone(), value);
    }
}

/// `gobrake` compares the case too, and looks only at the top level.
fn hide_secrets(values: &mut Map<String, Value>) {
    for (key, value) in values {
        if key.contains("password") || key.contains("secret") {
            *value = FILTERED.into();
        }
    }
}

fn frame(frame: &Frame) -> Value {
    let mut value = json!({
        "file": frame.file,
        "line": frame.line,
        "function": frame.split_function().1,
    });

    // The sources are there only on the machine that built the binary.
    if let Some(code) = code(frame).filter(|code| !code.is_empty()) {
        value["code"] = code.into();
    }
    value
}

fn code(frame: &Frame) -> Option<Map<String, Value>> {
    let line = usize::try_from(frame.line).ok()?;
    let file = File::open(&frame.file).ok()?;

    BufReader::new(file)
        .lines()
        .enumerate()
        .map(|(i, text)| (i + 1, text))
        .skip_while(|(i, _)| i + CODE_LINES < line)
        .take_while(|(i, _)| *i <= line + CODE_LINES)
        .map(|(i, text)| {
            let mut text = text.ok()?;
            text.truncate(text.floor_char_boundary(MAX_CODE_LINE));
            Some((i.to_string(), text.into()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_around_a_line() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.rs");
        let long = "é".repeat(MAX_CODE_LINE);
        std::fs::write(&file, format!("1\n2\n3\n{long}\n5\n6\n7\n")).unwrap();

        let code = |line| {
            code(&Frame {
                function: String::new(),
                file: file.to_string_lossy().into_owned(),
                line,
            })
            .unwrap()
        };

        let lines = code(4);
        assert_eq!(lines.keys().collect::<Vec<_>>(), ["2", "3", "4", "5", "6"]);
        assert_eq!(lines["4"].as_str().unwrap().len(), MAX_CODE_LINE);
        assert_eq!(code(1).keys().collect::<Vec<_>>(), ["1", "2", "3"]);
    }

    #[test]
    fn hides_only_lower_case_secrets() {
        let Value::Object(mut values) = json!({"my-password": "a", "X-Secret": "b", "c": "d"})
        else {
            unreachable!()
        };
        hide_secrets(&mut values);
        assert_eq!(
            Value::Object(values),
            json!({"my-password": FILTERED, "X-Secret": "b", "c": "d"})
        );
    }
}
