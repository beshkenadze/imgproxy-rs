use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};
use imgproxy_errorreport_airbrake as airbrake;
use imgproxy_errorreport_bugsnag as bugsnag;
use imgproxy_errorreport_honeybadger as honeybadger;
use imgproxy_errorreport_sentry as sentry;

#[derive(Clone, Debug, Default)]
pub struct Config {
    pub airbrake: airbrake::Config,
    pub bugsnag: bugsnag::Config,
    pub honeybadger: honeybadger::Config,
    pub sentry: sentry::Config,
}

impl Config {
    pub fn load_from_env(env: &Env) -> Result<Self> {
        fn set<T>(field: &mut T, loaded: Result<T>) -> Result<()> {
            *field = loaded?;
            Ok(())
        }

        let mut c = Self::default();

        env::join([
            set(&mut c.airbrake, airbrake::Config::load_from_env(env)),
            set(&mut c.bugsnag, bugsnag::Config::load_from_env(env)),
            set(&mut c.honeybadger, honeybadger::Config::load_from_env(env)),
            set(&mut c.sentry, sentry::Config::load_from_env(env)),
        ])?;

        Ok(c)
    }

    pub fn validate(&self, _env: &Env) -> Result<()> {
        env::join([
            self.airbrake.validate(),
            self.bugsnag.validate(),
            self.honeybadger.validate(),
            self.sentry.validate(),
        ])
    }
}
