//! Port of `Unmarshal` of `github.com/DarthSim/godotenv` v1.3.1, the dialect
//! of the env files that imgproxy reads. It works line by line: a quoted
//! value cannot span lines, and the quirks of the comment stripping matter.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::Env;

/// Go `bufio.MaxScanTokenSize`.
const MAX_LINE_SIZE: usize = 64 * 1024;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the pattern is a valid regexp")
}

// Go's `\s` is this ASCII set.
static EXPORT: LazyLock<Regex> =
    LazyLock::new(|| regex(r"^[\t\n\f\r ]*(?:export[\t\n\f\r ]+)?(.*?)[\t\n\f\r ]*$"));
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| regex(r"\\."));
static UNESCAPE_CHARS: LazyLock<Regex> = LazyLock::new(|| regex(r"\\([^$])"));
static EXPAND_VAR: LazyLock<Regex> = LazyLock::new(|| regex(r"(\\)?(\$)(\()?\{?([A-Z0-9_]+)?\}?"));

/// Parses the variables of `source`. References to variables are resolved
/// against the lines above, then against `env`.
pub(crate) fn unmarshal(source: &str, env: &Env) -> Result<BTreeMap<String, String>, &'static str> {
    if source.split('\n').any(|line| line.len() >= MAX_LINE_SIZE) {
        return Err("bufio.Scanner: token too long");
    }

    let mut vars = BTreeMap::new();
    for line in source.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let (key, value) = parse_line(line, &vars, env)?;
        vars.insert(key, value);
    }
    Ok(vars)
}

fn parse_line(
    line: &str,
    vars: &BTreeMap<String, String>,
    env: &Env,
) -> Result<(String, String), &'static str> {
    let line = strip_comment(line);

    // A colon before the first equals sign makes a YAML-style line.
    let (key, value) = line
        .split_once(['=', ':'])
        .ok_or("Can't separate key from value")?;

    Ok((
        EXPORT.replace(key, "$1").into_owned(),
        parse_value(value, vars, env),
    ))
}

/// Drops the comment but keeps the hashes in quotes. A segment between hashes
/// opens or closes a quotation if it has exactly one quote of either kind.
fn strip_comment(line: &str) -> String {
    let mut quotes_are_open = false;
    let mut kept: Vec<&str> = Vec::new();

    for segment in line.split('#') {
        if segment.matches('"').count() == 1 || segment.matches('\'').count() == 1 {
            if quotes_are_open {
                kept.push(segment);
            }
            quotes_are_open = !quotes_are_open;
        }
        if kept.is_empty() || quotes_are_open {
            kept.push(segment);
        }
    }

    kept.join("#")
}

fn parse_value(value: &str, vars: &BTreeMap<String, String>, env: &Env) -> String {
    let value = value.trim_matches(' ');
    if value.len() <= 1 {
        return value.to_owned();
    }

    let unquote = |quote: char| value.strip_prefix(quote)?.strip_suffix(quote);

    if let Some(value) = unquote('\'') {
        return value.to_owned();
    }
    let Some(value) = unquote('"') else {
        return expand_variables(value, vars, env);
    };

    let value = ESCAPE.replace_all(value, |c: &Captures| match &c[0] {
        r"\n" => "\n".to_owned(),
        r"\r" => "\r".to_owned(),
        other => other.to_owned(),
    });
    expand_variables(&UNESCAPE_CHARS.replace_all(&value, "$1"), vars, env)
}

fn expand_variables(value: &str, vars: &BTreeMap<String, String>, env: &Env) -> String {
    EXPAND_VAR
        .replace_all(value, |c: &Captures| {
            if c.get(1).is_some() {
                return c[0][1..].to_owned();
            }
            match c.get(4) {
                Some(name) => vars
                    .get(name.as_str())
                    .map(String::as_str)
                    .or_else(|| env.get(name.as_str()))
                    .unwrap_or_default()
                    .to_owned(),
                None => c[0].to_owned(),
            }
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(line: &str) -> String {
        let env = Env::from_pairs([("FROM_ENV", "env"), ("A", "env")]);
        let vars = unmarshal(&format!("A=1\n{line}"), &env).unwrap();
        vars["KEY"].clone()
    }

    #[test]
    fn keys() {
        for line in [
            "KEY=v",
            "KEY: v",
            "  KEY  = v",
            "export KEY=v",
            " export  KEY = v ",
            "KEY=v\r",
        ] {
            assert_eq!(value(line), "v", "{line:?}");
        }
    }

    #[test]
    fn values() {
        for (line, want) in [
            ("KEY=", ""),
            ("KEY=a=b:c", "a=b:c"),
            ("KEY=v # comment", "v"),
            ("KEY=v#comment", "v"),
            ("KEY=\"a#b\" # comment", "a#b"),
            ("KEY='a#b'", "a#b"),
            (r#"KEY="a\nb\tc\"d""#, "a\nbtc\"d"),
            (r"KEY='a\n$A'", r"a\n$A"),
            (r"KEY=a\nb", r"a\nb"),
            ("KEY=$A", "1"),
            ("KEY=\"x${A}y\"", "x1y"),
            ("KEY=${FROM_ENV}", "env"),
            ("KEY=$MISSING.", "."),
            (r"KEY=\$A", "$A"),
            (r#"KEY="\$A""#, "$A"),
            ("KEY=$(A)", "1)"),
            ("KEY=5$", "5$"),
        ] {
            assert_eq!(value(line), want, "{line:?}");
        }
    }

    #[test]
    fn comments_and_blank_lines_are_ignored() {
        let vars = unmarshal("\n  # A=1\n\t\nB=2\n", &Env::default()).unwrap();
        assert_eq!(vars, BTreeMap::from([("B".into(), "2".into())]));
    }

    #[test]
    fn errors() {
        let env = Env::default();
        assert_eq!(unmarshal("KEY", &env), Err("Can't separate key from value"));
        let long = "K=".to_owned() + &"v".repeat(MAX_LINE_SIZE);
        assert_eq!(unmarshal(&long, &env), Err("bufio.Scanner: token too long"));
    }
}
