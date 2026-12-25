//! The value parsers. The messages of the Go standard library (`strconv`,
//! `encoding/hex`, `os`) are part of the error texts, so they are kept.

use std::collections::HashMap;
use std::fmt::Write;
use std::num::IntErrorKind;
use std::{fs, io};

use imgproxy_base::errctx::{Error, Result};
use imgproxy_imagetype::Type;
use regex::Regex;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

#[derive(Clone, Debug)]
pub struct UrlReplacement {
    pub regexp: Regex,
    pub replacement: String,
}

pub(crate) fn parse_string(env: &str) -> Result<String> {
    Ok(env.to_owned())
}

pub(crate) fn parse_enum_value<'m, T>(map: &'m [(&str, T)], env: &str) -> Result<&'m T> {
    let env = env.to_lowercase();
    map.iter()
        .find(|(key, _)| *key == env)
        .map(|(_, value)| value)
        .ok_or_else(|| Error::text(format!("invalid value {}", quote(&env))))
}

pub(crate) fn parse_bool(env: &str) -> Result<bool> {
    match env {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Ok(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Ok(false),
        _ => Err(syntax_error("ParseBool", env)),
    }
}

pub(crate) fn parse_int(env: &str) -> Result<i64> {
    let (negative, digits) = match env.as_bytes().first() {
        Some(b'-') => (true, &env[1..]),
        Some(b'+') => (false, &env[1..]),
        _ => (false, env),
    };
    if digits.starts_with('+') {
        return Err(syntax_error("Atoi", env));
    }

    let magnitude: u64 = digits.parse().map_err(|err: std::num::ParseIntError| {
        if *err.kind() == IntErrorKind::PosOverflow {
            range_error("Atoi", env)
        } else {
            syntax_error("Atoi", env)
        }
    })?;

    let value = if negative {
        0i64.checked_sub_unsigned(magnitude)
    } else {
        i64::try_from(magnitude).ok()
    };
    value.ok_or_else(|| range_error("Atoi", env))
}

/// Unlike Go, does not accept hexadecimal floats.
pub(crate) fn parse_float(env: &str) -> Result<f64> {
    const FUNC: &str = "ParseFloat";

    let unsigned = env.trim_start_matches(['+', '-']);
    let is_signed_nan = unsigned.len() < env.len() && unsigned.eq_ignore_ascii_case("nan");
    if is_signed_nan || !underscores_ok(env) {
        return Err(syntax_error(FUNC, env));
    }

    let value: f64 = env
        .replace('_', "")
        .parse()
        .map_err(|_| syntax_error(FUNC, env))?;

    let is_inf_literal = unsigned.starts_with(['i', 'I']);
    if value.is_infinite() && !is_inf_literal {
        return Err(range_error(FUNC, env));
    }
    Ok(value)
}

/// Go allows an underscore only between two digits.
fn underscores_ok(s: &str) -> bool {
    let bytes = s.as_bytes();
    let is_digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    bytes
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == b'_')
        .all(|(i, _)| i > 0 && is_digit(i - 1) && is_digit(i + 1))
}

pub(crate) fn parse_mega_int(env: &str) -> Result<i64> {
    Ok((parse_float(env)? * 1_000_000.0) as i64)
}

pub(crate) fn parse_duration(env: &str) -> Result<Duration> {
    parse_int(env).map(Duration::seconds)
}

pub(crate) fn parse_duration_millis(env: &str) -> Result<Duration> {
    parse_int(env).map(Duration::milliseconds)
}

pub(crate) fn split_and_trim(env: &str, separator: &str) -> Vec<String> {
    env.split(separator).map(|p| p.trim().to_owned()).collect()
}

pub(crate) fn parse_string_slice(env: &str) -> Result<Vec<String>> {
    Ok(split_and_trim(env, ","))
}

pub(crate) fn parse_url_path(env: &str) -> Result<String> {
    let path = env.split(['?', '#']).next().unwrap_or_default();
    let path = path.strip_suffix('/').unwrap_or(path);

    if path.is_empty() || path.starts_with('/') {
        Ok(path.to_owned())
    } else {
        Ok(format!("/{path}"))
    }
}

fn image_type_by_name(name: &str) -> Result<Type> {
    Type::from_name(name).ok_or_else(|| Error::text(format!("unknown image format: {name}")))
}

pub(crate) fn parse_image_types(env: &str) -> Result<Vec<Type>> {
    env.split(',')
        .map(|p| image_type_by_name(p.trim()))
        .collect()
}

pub(crate) fn parse_image_types_quality(env: &str) -> Result<HashMap<Type, i64>> {
    let mut result = HashMap::new();

    for p in env.split(',') {
        let p = p.trim();
        let Some((name, quality)) = p.split_once('=') else {
            return Err(Error::text(format!("invalid format quality string: {p}")));
        };
        let (name, quality) = (name.trim(), quality.trim());

        if quality.is_empty() {
            return Err(Error::text(format!("missing quality for format: {name}")));
        }
        if name.is_empty() {
            return Err(Error::text(format!("missing image format in: {p}")));
        }

        let q = parse_int(quality)
            .ok()
            .filter(|q| (1..=100).contains(q))
            .ok_or_else(|| Error::text(format!("invalid quality: {quality}")))?;

        result.insert(image_type_by_name(name)?, q);
    }

    Ok(result)
}

pub(crate) fn parse_url_patterns(env: &str) -> Result<Vec<Regex>> {
    Ok(env
        .split(',')
        .map(|p| regexp_from_pattern(p.trim()))
        .collect())
}

pub(crate) fn parse_hex_slice(env: &str) -> Result<Vec<Vec<u8>>> {
    env.split(',')
        .map(|part| {
            decode_hex(part.trim()).map_err(|err| {
                Error::text(format!("{part} expected to be hex-encoded string: {err}"))
            })
        })
        .collect()
}

fn decode_hex(s: &str) -> std::result::Result<Vec<u8>, String> {
    let digits = s
        .bytes()
        .map(|b| {
            let c = char::from(b);
            c.to_digit(16).map(|d| d as u8).ok_or_else(|| {
                let mut msg = format!("encoding/hex: invalid byte: U+{b:04X}");
                if !c.is_control() {
                    let _ = write!(msg, " '{c}'");
                }
                msg
            })
        })
        .collect::<std::result::Result<Vec<u8>, String>>()?;

    if digits.len() % 2 != 0 {
        return Err("encoding/hex: odd length hex string".to_owned());
    }
    Ok(digits.chunks(2).map(|d| d[0] << 4 | d[1]).collect())
}

pub(crate) fn parse_string_map(env: &str) -> Result<HashMap<String, String>> {
    env.split(';')
        .map(str::trim)
        .filter(|kv| !kv.is_empty())
        .map(split_key_value)
        .collect()
}

fn split_key_value(kv: &str) -> Result<(String, String)> {
    kv.split_once('=')
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .ok_or_else(|| Error::text(format!("invalid key/value: {kv}")))
}

/// Converts a wildcard pattern to a regexp that matches a prefix. A `*`
/// matches everything except slashes, question marks and hashes.
pub fn regexp_from_pattern(pattern: &str) -> Regex {
    let parts: Vec<String> = pattern.split('*').map(regex::escape).collect();
    Regex::new(&format!("^{}", parts.join("([^/?#]*)")))
        .expect("an escaped wildcard pattern is a valid regexp")
}

pub(crate) fn parse_string_slice_file(env: &str) -> Result<Vec<String>> {
    let content =
        read_file(env).map_err(|err| Error::text(format!("can't read file {env}: {err}")))?;

    Ok(content
        .split('\n')
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect())
}

pub(crate) fn parse_url_replacements(env: &str) -> Result<Vec<UrlReplacement>> {
    env.split(';')
        .map(|kv| {
            split_key_value(kv).map(|(pattern, replacement)| UrlReplacement {
                regexp: regexp_from_pattern(&pattern),
                replacement,
            })
        })
        .collect()
}

pub(crate) fn parse_date_time(env: &str) -> Result<Option<OffsetDateTime>> {
    OffsetDateTime::parse(env, &Rfc3339)
        .map(Some)
        .map_err(|err| Error::text(format!("parsing time {}: {err}", quote(env))))
}

pub(crate) fn parse_existing_file_path(env: &str) -> Result<String> {
    let info = fs::metadata(env).map_err(|err| {
        Error::text(format!(
            "cannot access file {env}: {}",
            path_error("stat", env, &err)
        ))
    })?;

    if info.is_dir() {
        return Err(Error::text(format!(
            "{env} is a directory, expected a file"
        )));
    }
    Ok(env.to_owned())
}

/// Go `os.ReadFile`, with the text of its error.
pub(crate) fn read_file(path: &str) -> std::result::Result<String, String> {
    match fs::read(path) {
        Ok(data) => Ok(String::from_utf8_lossy(&data).into_owned()),
        Err(err) => {
            // Go and Rust both open a directory and fail on the first read.
            let op = if err.kind() == io::ErrorKind::IsADirectory {
                "read"
            } else {
                "open"
            };
            Err(path_error(op, path, &err))
        }
    }
}

/// The text of a Go `fs.PathError`: "stat /a: no such file or directory",
/// where Rust says "No such file or directory (os error 2)".
fn path_error(op: &str, path: &str, err: &io::Error) -> String {
    format!("{op} {path}: {}", imgproxy_base::oserr::errno_text(err))
}

fn syntax_error(func: &str, value: &str) -> Error {
    num_error(func, value, "invalid syntax")
}

fn range_error(func: &str, value: &str) -> Error {
    num_error(func, value, "value out of range")
}

fn num_error(func: &str, value: &str, reason: &str) -> Error {
    Error::text(format!(
        "strconv.{func}: parsing {}: {reason}",
        quote(value)
    ))
}

/// Go `%q`, except that non-ASCII characters are never escaped.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0b' => out.push_str("\\v"),
            c if c.is_ascii_control() => {
                let _ = write!(out, "\\x{:02x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
