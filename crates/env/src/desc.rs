use std::borrow::Cow;
use std::fmt::Display;

use imgproxy_base::errctx::{Error, Result};

use crate::Env;
use crate::parsers::{parse_enum_value, split_and_trim};

const DOCS_URL: &str = "https://docs.imgproxy.net/configuration/options#";

pub(crate) enum Parser<V: 'static> {
    /// The zero value descriptor: parsing does nothing.
    Skip,
    Value(fn(&str) -> Result<V>),
    /// The function is `V::clone`, stored so that `Desc` needs no bound on `V`.
    Enum(&'static [(&'static str, V)], fn(&V) -> V),
    /// Splits by the value of the named variable, a comma if it is not set.
    SplitBy {
        separator_name: &'static str,
        build: fn(Vec<String>) -> V,
    },
}

impl<V> Clone for Parser<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for Parser<V> {}

/// Describes an environment variable whose value has the type `V`.
///
/// [`Desc::none`] is the Go zero value: it reads nothing and parses to
/// nothing, so a struct of descriptors can leave some of them out.
pub struct Desc<V: 'static> {
    pub name: &'static str,
    format: Option<&'static str>,
    docs_url_override: Option<&'static str>,
    parser: Parser<V>,
}

impl<V> Clone for Desc<V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for Desc<V> {}

impl<V> Default for Desc<V> {
    fn default() -> Self {
        Self::none()
    }
}

impl<V> Desc<V> {
    pub(crate) const fn new(
        name: &'static str,
        format: Option<&'static str>,
        parser: Parser<V>,
    ) -> Self {
        Self {
            name,
            format,
            docs_url_override: None,
            parser,
        }
    }

    pub const fn none() -> Self {
        Self::new("", None, Parser::Skip)
    }

    pub const fn with_docs_url(mut self, url: &'static str) -> Self {
        self.docs_url_override = Some(url);
        self
    }

    pub const fn with_format(mut self, format: &'static str) -> Self {
        self.format = Some(format);
        self
    }

    /// Go `GetEnv`: the raw value, `None` if the variable is unset or empty.
    pub fn get_env<'e>(&self, env: &'e Env) -> Option<&'e str> {
        env.get(self.name).filter(|v| !v.is_empty())
    }

    /// Parses the variable into `value`. Leaves `value` untouched if the
    /// variable is unset or blank, or if it does not parse.
    pub fn parse(&self, env: &Env, value: &mut V) -> Result<()> {
        let Some(raw) = self.get_env(env).filter(|v| !v.trim().is_empty()) else {
            return Ok(());
        };

        let parsed = match self.parser {
            Parser::Skip => return Ok(()),
            Parser::Value(parse) => parse(raw),
            Parser::Enum(map, clone) => parse_enum_value(map, raw).map(clone),
            Parser::SplitBy {
                separator_name,
                build,
            } => {
                let separator = env
                    .get(separator_name)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(",");
                Ok(build(split_and_trim(raw, separator)))
            }
        };

        *value = parsed.map_err(|err| self.errorf(format_args!("parse error: {err}")))?;
        Ok(())
    }

    pub fn error_parse(&self, err: impl Display) -> Error {
        self.errorf(format_args!("failed to parse: {err}"))
    }

    pub fn error_empty(&self) -> Error {
        self.errorf("cannot be empty")
    }

    pub fn error_range(&self) -> Error {
        self.errorf("out of range")
    }

    pub fn error_zero_or_negative(&self) -> Error {
        self.errorf("cannot be zero or negative")
    }

    pub fn error_negative(&self) -> Error {
        self.errorf("cannot be negative")
    }

    /// Go `Errorf`; format the message with `format_args!`.
    pub fn errorf(&self, msg: impl Display) -> Error {
        Error::text(format!(
            "invalid {} value (format: {}): {msg}, see {}",
            self.name,
            self.format(),
            self.docs_url(),
        ))
    }

    /// Logs a warning with the name, the format and the current value.
    pub fn warn(&self, env: &Env, msg: &str) {
        tracing::warn!(
            name = self.name,
            format = %self.format(),
            value = self.get_env(env).unwrap_or_default(),
            "{msg}"
        );
    }

    /// The format description; for an enum, its keys.
    pub fn format(&self) -> Cow<'static, str> {
        match (self.format, self.parser) {
            (Some(format), _) => Cow::Borrowed(format),
            (None, Parser::Enum(map, _)) => {
                let keys: Vec<&str> = map.iter().map(|(key, _)| *key).collect();
                Cow::Owned(keys.join("|"))
            }
            (None, _) => Cow::Borrowed(""),
        }
    }

    fn docs_url(&self) -> Cow<'static, str> {
        match self.docs_url_override {
            Some(url) if !url.is_empty() => Cow::Borrowed(url),
            _ => Cow::Owned(format!("{DOCS_URL}{}", self.name)),
        }
    }
}
