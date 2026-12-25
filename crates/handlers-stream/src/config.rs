use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_httpheaders as httpheaders;

#[derive(Clone, Debug)]
pub struct Config {
    /// The headers of the user request that go to the source.
    pub passthrough_request_headers: Vec<String>,
    /// The headers of the source response that go to the client.
    pub passthrough_response_headers: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            passthrough_request_headers: [
                httpheaders::IF_NONE_MATCH,
                httpheaders::IF_MODIFIED_SINCE,
                httpheaders::ACCEPT_ENCODING,
                httpheaders::RANGE,
            ]
            .map(str::to_owned)
            .into(),
            passthrough_response_headers: [
                httpheaders::CONTENT_TYPE,
                httpheaders::CONTENT_ENCODING,
                httpheaders::CONTENT_RANGE,
                httpheaders::ACCEPT_RANGES,
                httpheaders::LAST_MODIFIED,
                httpheaders::ETAG,
            ]
            .map(str::to_owned)
            .into(),
        }
    }
}

impl Config {
    /// No variable changes this config, as in Go.
    pub fn load_from_env(_env: &Env) -> Result<Self> {
        Ok(Self::default())
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        Ok(())
    }
}
