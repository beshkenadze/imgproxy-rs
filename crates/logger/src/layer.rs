use std::fmt::Debug;
use std::sync::Arc;

use tracing::field::{Field, Visit};
use tracing::subscriber::Interest;
use tracing::{Event, Metadata, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

use crate::{Attr, Handler, Level, Value};

/// Turns `tracing` events into records.
///
/// Events of other crates (`hyper`, `h2`, ...) are ignored: the Go libraries
/// do not write to the imgproxy log.
pub struct TracingLayer {
    /// `None` is the global handler, which can change.
    handler: Option<Arc<Handler>>,
}

impl TracingLayer {
    pub fn new(handler: Arc<Handler>) -> Self {
        Self {
            handler: Some(handler),
        }
    }

    pub(crate) fn global() -> Self {
        Self { handler: None }
    }

    fn handler(&self) -> Option<Arc<Handler>> {
        self.handler.clone().or_else(crate::current)
    }
}

impl<S: Subscriber> Layer<S> for TracingLayer {
    /// The level is not decided here, because `tracing` caches the answer and
    /// the handler can get hooks or be muted later.
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if is_own_event(metadata) {
            Interest::sometimes()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>, _: Context<'_, S>) -> bool {
        is_own_event(metadata)
            && self
                .handler()
                .is_some_and(|h| h.enabled(level(metadata.level())))
    }

    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        let Some(handler) = self.handler() else {
            return;
        };

        let mut fields = Fields::default();
        event.record(&mut fields);
        handler.log(
            level(event.metadata().level()),
            fields.message,
            fields.attrs,
        );
    }
}

fn is_own_event(metadata: &Metadata<'_>) -> bool {
    metadata.is_event() && metadata.target().starts_with("imgproxy")
}

fn level(level: &tracing::Level) -> Level {
    match *level {
        tracing::Level::ERROR => Level::Error,
        tracing::Level::WARN => Level::Warn,
        tracing::Level::INFO => Level::Info,
        _ => Level::Debug,
    }
}

#[derive(Default)]
struct Fields {
    message: String,
    attrs: Vec<Attr>,
}

impl Fields {
    fn add(&mut self, field: &Field, value: impl Into<Value>) {
        let value = value.into();
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            self.attrs.push(Attr::new(field.name(), value));
        }
    }
}

impl Visit for Fields {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.add(field, value);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.add(field, value);
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.add(field, value);
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.add(field, value);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.add(field, value);
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.add(field, Value::Error(value.to_string()));
    }

    /// Also gets the values recorded with `%`, already in their display form.
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        self.add(field, format!("{value:?}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{SharedBuf, strip_time};
    use crate::{Config, Format};
    use std::io;
    use tracing_subscriber::layer::SubscriberExt;

    const FORMATS: [Format; 4] = [
        Format::Structured,
        Format::Pretty,
        Format::Json,
        Format::Gcp,
    ];

    fn handler(level: Level, format: Format) -> (Arc<Handler>, SharedBuf) {
        let buf = SharedBuf::default();
        let handler = Handler::new(
            buf.clone(),
            Config {
                level,
                format,
                ..Config::default()
            },
        );
        (Arc::new(handler), buf)
    }

    fn with_layer(handler: &Arc<Handler>, f: impl FnOnce()) {
        let layer = TracingLayer::new(Arc::clone(handler));
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), f);
    }

    #[test]
    fn events_and_log_calls_give_the_same_bytes() {
        for format in FORMATS {
            let (handler, buf) = handler(Level::Debug, format);
            let err = io::Error::other("no \"disk\"");

            with_layer(&handler, || {
                tracing::warn!(
                    z = "a b",
                    int = -5,
                    uint = 7_usize,
                    float = 1.5e-7,
                    ok = true,
                    error = &err as &dyn std::error::Error,
                    display = %"shown",
                    "it {}",
                    "broke"
                );
            });
            let from_event = strip_time(format, &buf.take());

            handler.log(
                Level::Warn,
                "it broke",
                vec![
                    Attr::new("z", "a b"),
                    Attr::new("int", -5_i64),
                    Attr::new("uint", 7_u64),
                    Attr::new("float", 1.5e-7),
                    Attr::new("ok", true),
                    Attr::new("error", Value::Error("no \"disk\"".into())),
                    Attr::new("display", "shown"),
                ],
            );
            let from_log = strip_time(format, &buf.take());

            assert!(from_log.contains("it broke"));
            assert_eq!(from_event, from_log);
        }
    }

    #[test]
    fn levels_are_filtered() {
        let (handler, buf) = handler(Level::Warn, Format::Structured);
        with_layer(&handler, || {
            tracing::trace!("trace");
            tracing::debug!("debug");
            tracing::info!("info");
            tracing::warn!("warn");
            tracing::error!("error");
        });

        let out = strip_time(Format::Structured, &buf.take());
        assert!(out.starts_with("level=\"WARNING\" msg=\"warn\"\n"), "{out}");
        assert!(out.ends_with("level=\"ERROR\" msg=\"error\"\n"), "{out}");
        assert_eq!(out.lines().count(), 2);
    }

    #[test]
    fn events_of_other_crates_are_ignored() {
        let (handler, buf) = handler(Level::Debug, Format::Structured);
        with_layer(&handler, || {
            tracing::error!(target: "hyper::proto", "connection error");
        });
        assert_eq!(buf.take(), "");
    }

    #[test]
    fn hook_added_after_the_callsite_was_seen_gets_events() {
        struct All(SharedBuf);
        impl crate::Hook for All {
            fn enabled(&self, _: Level) -> bool {
                true
            }
            fn fire(
                &self,
                _: &crate::Record,
                _: &[Attr],
                formatted: &[u8],
            ) -> imgproxy_base::errctx::Result<()> {
                io::Write::write_all(&mut self.0.clone(), formatted)?;
                Ok(())
            }
        }

        let (handler, buf) = handler(Level::Error, Format::Structured);
        let hooked = SharedBuf::default();
        with_layer(&handler, || {
            let event = || tracing::debug!("quiet");
            event();
            handler.add_hook(Arc::new(All(hooked.clone())));
            event();
        });

        assert_eq!(buf.take(), "");
        assert_eq!(hooked.take().lines().count(), 1);
    }
}
