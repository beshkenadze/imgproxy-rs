use std::sync::Arc;

use imgproxy_base::errctx::Result;

use crate::{Config, Request};

/// Creates [`Request`]s from user requests.
#[derive(Clone, Debug)]
pub struct Factory {
    config: Arc<Config>,
}

impl Factory {
    pub fn new(config: Config) -> Result<Self> {
        config.validate()?;

        Ok(Self {
            config: Arc::new(config),
        })
    }

    pub fn new_request<B>(&self, req: &http::Request<B>) -> Request {
        Request::new(Arc::clone(&self.config), req.headers())
    }
}
