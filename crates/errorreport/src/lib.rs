//! Port of the Go `errorreport` package. Its backends are crates of their own.

mod config;
mod test_reporter;

use std::collections::HashMap;
use std::sync::Arc;

use http::Request;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_errorreport_airbrake as airbrake;
use imgproxy_errorreport_bugsnag as bugsnag;
use imgproxy_errorreport_honeybadger as honeybadger;
use imgproxy_errorreport_sentry as sentry;
use imgproxy_meta::{Meta, Value};
use imgproxy_options::Options;

pub use config::Config;
pub use imgproxy_errorreport_common::RemoteAddr;
pub use test_reporter::{TestReport, TestReporter};

/// What an error reporter must implement (the Go `reporter` interface).
trait Backend: Send + Sync {
    fn report(&self, err: &Error, req: Option<&Arc<Request<()>>>, meta: &HashMap<String, Value>);
    fn close(&self);
}

macro_rules! impl_backend {
    ($($backend:ident),*) => {$(
        impl Backend for $backend::Reporter {
            fn report(
                &self,
                err: &Error,
                req: Option<&Arc<Request<()>>>,
                meta: &HashMap<String, Value>,
            ) {
                $backend::Reporter::report(self, err, req, meta);
            }

            fn close(&self) {
                $backend::Reporter::close(self);
            }
        }
    )*};
}

impl_backend!(airbrake, bugsnag, honeybadger, sentry);

fn boxed<B: Backend + 'static>(backend: B) -> Box<dyn Backend> {
    Box::new(backend)
}

pub struct Reporter {
    reporters: Vec<Box<dyn Backend>>,
}

impl Reporter {
    pub fn new(config: &Config, env: &Env) -> Result<Self> {
        config.validate(env)?;

        let reporters = [
            bugsnag::Reporter::new(&config.bugsnag)?.map(boxed),
            honeybadger::Reporter::new(&config.honeybadger)?.map(boxed),
            sentry::Reporter::new(&config.sentry)?.map(boxed),
            airbrake::Reporter::new(&config.airbrake)?.map(boxed),
        ];

        Ok(Self {
            reporters: reporters.into_iter().flatten().collect(),
        })
    }

    /// A reporter that captures the reports in the returned [`TestReporter`].
    pub fn new_test() -> (Self, TestReporter) {
        let test_reporter = TestReporter::default();
        let reporter = Self {
            reporters: vec![Box::new(test_reporter.clone())],
        };

        (reporter, test_reporter)
    }

    /// Whether [`Reporter::report`] does anything.
    pub fn is_enabled(&self) -> bool {
        !self.reporters.is_empty()
    }

    /// Reports an error with the request and the metadata of `ctx`. There may
    /// be no request if the error does not come from one.
    pub fn report(&self, ctx: &Meta, err: &Error) {
        if !self.is_enabled() {
            return;
        }

        let mut extra = ctx.map(|key, value| {
            let value = match value.downcast_ref::<Options>() {
                Some(o) => Arc::new(o.nested_map()),
                None => value.clone(),
            };

            Some((key.to_owned(), value))
        });

        let url = err.docs_url();
        if !url.is_empty() {
            extra.insert("Documentation URL".to_owned(), Arc::new(url.to_owned()));
        }

        for reporter in &self.reporters {
            reporter.report(err, ctx.request(), &extra);
        }
    }

    pub fn close(&self) {
        for reporter in &self.reporters {
            reporter.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use imgproxy_errorreport_common::testing::{FakeServer, Response};
    use imgproxy_meta::KEY_REQ_ID;

    use super::*;

    fn request() -> Arc<Request<()>> {
        Arc::new(Request::get("http://example.com/").body(()).unwrap())
    }

    fn text(report: &TestReport, key: &str) -> String {
        report.meta[key].downcast_ref::<String>().unwrap().clone()
    }

    #[test]
    fn report_with_nil_request() {
        let (r, tr) = Reporter::new_test();
        assert!(!tr.called());

        r.report(&Meta::background(), &Error::text("boom"));

        assert!(tr.called());
        let report = &tr.reports()[0];
        assert!(report.req.is_none());
        assert!(report.meta.is_empty());
        assert_eq!(report.err.to_string(), "boom");
    }

    #[test]
    fn report_with_nil_request_and_docs_url() {
        let (r, tr) = Reporter::new_test();
        let err = Error::text("boom").with_docs_url("https://example.com/docs");

        r.report(&Meta::background(), &err);

        let report = &tr.reports()[0];
        assert!(report.req.is_none());
        assert_eq!(report.meta.len(), 1);
        assert_eq!(
            text(report, "Documentation URL"),
            "https://example.com/docs"
        );
    }

    #[test]
    fn report_with_request_and_metadata() {
        let (r, tr) = Reporter::new_test();
        let req = request();
        let ctx = Meta::background().new_context(Some(req.clone()));
        ctx.set(KEY_REQ_ID, "abc123".to_owned());
        let err = Error::text("boom").with_docs_url("https://example.com/docs");

        r.report(&ctx, &err);

        let report = &tr.reports()[0];
        assert!(Arc::ptr_eq(&req, report.req.as_ref().unwrap()));
        assert_eq!(report.meta.len(), 2);
        assert_eq!(text(report, "Request ID"), "abc123");
        assert_eq!(
            text(report, "Documentation URL"),
            "https://example.com/docs"
        );
    }

    #[test]
    fn report_passes_through_all_values() {
        let (r, tr) = Reporter::new_test();
        let ctx = Meta::background().new_context(None);
        ctx.set("String", "value".to_owned());
        ctx.set("Ints", vec![1, 2, 3]);
        ctx.set("Map", HashMap::from([("a", 1), ("b", 2)]));

        r.report(&ctx, &Error::text("boom"));

        let report = &tr.reports()[0];
        assert_eq!(report.meta.len(), 3);
        assert_eq!(text(report, "String"), "value");
        assert_eq!(
            report.meta["Ints"].downcast_ref::<Vec<i32>>().unwrap(),
            &[1, 2, 3]
        );
        assert!(report.meta["Map"].is::<HashMap<&str, i32>>());
    }

    #[test]
    fn report_nests_options() {
        let (r, tr) = Reporter::new_test();
        let ctx = Meta::background().new_context(None);
        let o = Options::new();
        o.set("crop.width", 10_i64);
        ctx.set(imgproxy_meta::KEY_OPTIONS, o);

        r.report(&ctx, &Error::text("boom"));

        let report = &tr.reports()[0];
        let nested = report.meta[imgproxy_meta::KEY_OPTIONS]
            .downcast_ref::<imgproxy_options::NestedMap>()
            .unwrap();
        assert_eq!(nested.keys().collect::<Vec<_>>(), ["crop"]);
    }

    #[test]
    fn report_with_nil_request_but_context_metadata() {
        let (r, tr) = Reporter::new_test();
        let ctx = Meta::background().new_context(None);
        ctx.set(KEY_REQ_ID, "abc123".to_owned());

        r.report(&ctx, &Error::text("boom"));

        let report = &tr.reports()[0];
        assert!(report.req.is_none());
        assert_eq!(report.meta.len(), 1);
        assert_eq!(text(report, "Request ID"), "abc123");
    }

    #[test]
    fn every_backend_gets_the_report() {
        let server = FakeServer::start(|_| Response::new(200, "{}"));
        let mut config = Config::load_from_env(&Env::from_pairs([
            (
                "IMGPROXY_SENTRY_DSN",
                &*format!("{}/7", server.url.replace("http://", "http://key@")),
            ),
            ("IMGPROXY_HONEYBADGER_KEY", "key"),
            ("HONEYBADGER_ENDPOINT", &server.url),
            ("IMGPROXY_BUGSNAG_KEY", "166f5ad3590596f9aa8d601ea89af845"),
            ("IMGPROXY_AIRBRAKE_PROJECT_ID", "42"),
            ("IMGPROXY_AIRBRAKE_PROJECT_KEY", "key"),
        ]))
        .unwrap();
        // No variable sets these.
        config.bugsnag.endpoint = Some(format!("{}/bugsnag", server.url));
        config.airbrake.host.clone_from(&server.url);
        config.airbrake.remote_config_host.clone_from(&server.url);

        let r = Reporter::new(&config, &Env::default()).unwrap();
        r.report(
            &Meta::background().new_context(Some(request())),
            &Error::text("boom"),
        );
        r.close();

        let mut uris = Vec::new();
        while uris.len() < 4 {
            let received = server.next();
            // The other request is for the remote configuration of Airbrake.
            if received.method == "POST" {
                assert!(String::from_utf8_lossy(&received.body).contains("boom"));
                uris.push(received.uri);
            }
        }
        uris.sort();
        assert_eq!(
            uris,
            [
                "/api/7/envelope/",
                "/api/v3/projects/42/notices",
                "/bugsnag",
                "/v1/notices"
            ]
        );
    }

    #[test]
    fn report_without_backends() {
        let config = Config::load_from_env(&Env::default()).unwrap();
        let r = Reporter::new(&config, &Env::default()).unwrap();
        assert!(!r.is_enabled());
        r.report(&Meta::background(), &Error::text("boom"));
        r.close();
    }
}
