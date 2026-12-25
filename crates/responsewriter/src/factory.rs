use std::sync::Arc;

use imgproxy_base::errctx::Result;

use imgproxy_env::Env;

use crate::{Config, HttpResponseWriter, Writer};

/// Creates response writers.
#[derive(Clone)]
pub struct Factory {
    config: Arc<Config>,
}

impl Factory {
    pub fn new(config: &Config, env: &Env) -> Result<Self> {
        config.validate(env)?;

        Ok(Self {
            config: Arc::new(config.clone()),
        })
    }

    pub fn new_writer(&self, rw: HttpResponseWriter) -> Writer {
        Writer::new(Arc::clone(&self.config), rw)
    }
}
