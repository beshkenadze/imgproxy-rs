mod config;
mod go_cases;
mod presets;
mod processing_options;

use imgproxy_env::Env;

use crate::{Config, Parser};

fn new_parser(config: Config) -> imgproxy_base::errctx::Result<Parser> {
    Parser::new(config, &Env::default())
}
