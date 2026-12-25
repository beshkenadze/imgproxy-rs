use std::collections::BTreeMap;

use imgproxy_base::errctx::Result;
use imgproxy_env::Env;

use crate::Config;
use crate::errors::new_security_options_error;
use crate::presets::parse_presets;
use crate::url_options::UrlOption;

/// Parses request paths into `Options` instances.
#[derive(Debug)]
pub struct Parser {
    pub(crate) config: Config,
    pub(crate) presets: BTreeMap<String, Vec<UrlOption>>,
}

impl Parser {
    pub fn new(config: Config, env: &Env) -> Result<Self> {
        config.validate(env)?;

        let p = Self {
            presets: parse_presets(&config)?,
            config,
        };

        p.validate_presets()?;

        Ok(p)
    }

    pub fn is_security_options_allowed(&self) -> Result<()> {
        if self.config.allow_security_options {
            Ok(())
        } else {
            Err(new_security_options_error())
        }
    }
}
