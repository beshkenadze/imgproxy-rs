//! The global logger. One test, because the state belongs to the process.

use std::sync::{Arc, Mutex};

use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_logger::{self as logger, Attr, Config, Format, Hook, Level, Record};

#[derive(Default)]
struct Messages(Mutex<Vec<String>>);

impl Hook for Messages {
    fn enabled(&self, level: Level) -> bool {
        level >= Level::Warn
    }

    fn fire(&self, record: &Record, _: &[Attr], _: &[u8]) -> Result<()> {
        self.0.lock().unwrap().push(record.message.clone());
        Ok(())
    }
}

#[test]
fn global_logger() {
    let config = |level| Config {
        level,
        format: Format::Structured,
        ..Config::default()
    };
    let event = |msg: &str| tracing::warn!(target: "imgproxy_test", "{msg}");

    // The subscriber is installed once, the handler can be replaced.
    logger::init(config(Level::Info)).unwrap();
    logger::init(config(Level::Critical)).unwrap();
    assert_eq!(logger::level(), Level::Critical);

    let hook = Arc::new(Messages::default());
    logger::add_hook(hook.clone());

    event("event");
    logger::log(Level::Warn, "log", vec![]);

    logger::mute();
    event("muted event");
    logger::log(Level::Warn, "muted log", vec![]);
    logger::unmute();

    logger::deprecated(&Env::from_pairs([("A", "b")]), "Old", "New", &[]);

    assert_eq!(
        *hook.0.lock().unwrap(),
        ["event", "log", "Old is deprecated, use New instead"]
    );
}
