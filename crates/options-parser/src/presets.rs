use std::collections::BTreeMap;

use imgproxy_base::errctx::{Error, Result};
use imgproxy_options::Options;

use crate::url_options::{UrlOption, parse_url_options};
use crate::{Config, Parser};

pub(crate) fn parse_presets(config: &Config) -> Result<BTreeMap<String, Vec<UrlOption>>> {
    config
        .presets
        .iter()
        .map(|preset| preset.trim_matches(' '))
        .filter(|preset| !preset.is_empty() && !preset.starts_with('#'))
        .map(|preset| parse_preset(preset, &config.arguments_separator))
        .collect()
}

fn parse_preset(preset: &str, arguments_separator: &str) -> Result<(String, Vec<UrlOption>)> {
    let parts: Vec<&str> = preset.split('=').collect();
    let &[name, value] = parts.as_slice() else {
        return Err(Error::text(format!("invalid preset string: {preset}")));
    };

    let name = name.trim_matches(' ');
    if name.is_empty() {
        return Err(Error::text(format!("empty preset name: {preset}")));
    }

    let value = value.trim_matches(' ');
    if value.is_empty() {
        return Err(Error::text(format!("empty preset value: {preset}")));
    }

    let parts: Vec<&str> = value.split('/').collect();
    let (opts, rest) = parse_url_options(&parts, arguments_separator);

    if !rest.is_empty() {
        return Err(Error::text(format!("invalid preset value: {preset}")));
    }

    Ok((name.to_owned(), opts))
}

impl Parser {
    /// Applies every preset to a new `Options` instance.
    pub(crate) fn validate_presets(&self) -> Result<()> {
        for (name, opts) in &self.presets {
            self.apply_url_options(&Options::new(), opts, true, &[name])
                .map_err(|err| err.with_prefix(format!("error in preset `{name}`")))?;
        }

        Ok(())
    }
}
