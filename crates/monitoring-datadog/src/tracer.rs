use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use http::{HeaderMap, Request};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;

use crate::config::Config;
use crate::container::Container;
use crate::log::warn;
use crate::propagator::{Local, Propagator, Remote};
use crate::sampler::Sampler;
use crate::settings::{self, Settings};
use crate::span::{SOURCE_MAPPING, Span, SpanData, lock};
use crate::trace::{Trace, TraceId};
use crate::writer::{Transport, Writer};
use crate::{LANGUAGE, process_tags, startup_log};

const PRIORITY: &str = "_sampling_priority_v1";
const TOP_LEVEL: &str = "_dd.top_level";
const MEASURED: &str = "_dd.measured";

pub(crate) struct Tracer {
    service: String,
    settings: Settings,
    runtime_id: String,
    process_tags: String,
    pid: f64,
    propagator: Propagator,
    sampler: Arc<Sampler>,
    writer: Writer,
}

impl Tracer {
    pub(crate) async fn new(config: &Config, container: &Container, env: &Env) -> Result<Self> {
        let settings = Settings::new(env);
        let sampler = Arc::new(Sampler::new(settings.sample_rate, settings.rate_limit));
        let (host, port) = (&config.agent_host, config.trace_port);
        let transport = Transport::new(host, port, container, &settings, env)
            .map_err(|err| Error::text(err.to_string()))?;
        if config.trace_startup_logs {
            startup_log::write(config, &settings, &transport).await;
        }

        Ok(Self {
            service: config.service.clone(),
            runtime_id: uuid(),
            process_tags: if settings.process_tags {
                process_tags::collect()
            } else {
                String::new()
            },
            pid: f64::from(std::process::id()),
            propagator: settings::propagator(env),
            writer: Writer::new(transport, sampler.clone(), &settings),
            sampler,
            settings,
        })
    }

    pub(crate) async fn stop(&self) {
        self.writer.stop().await;
    }

    pub(crate) fn start_request(&self, req: &Request<()>, request_uri: &str) -> Option<Span> {
        if !self.settings.tracing_enabled {
            return None;
        }

        let mut remote = self.propagator.extract(req.headers()).unwrap_or(Remote {
            baggage_only: true,
            ..Remote::default()
        });

        let started = Instant::now();
        let mut data = new_span("request", now());
        if remote.baggage_only {
            remote.trace_id.lower = data.span_id;
            if self.settings.trace_id_128 {
                let seconds = (data.start / 1_000_000_000) as u32;
                remote.trace_id.upper = u64::from(seconds) << 32;
            }
        } else {
            data.parent_id = remote.span_id;
            if !remote.origin.is_empty() {
                data.set_meta("_dd.origin", remote.origin.clone());
            }
            if !remote.reparent_id.is_empty() {
                data.set_meta("_dd.parent_id", remote.reparent_id);
            }
        }
        data.trace_id = remote.trace_id.lower;
        data.set_meta("span.type", "web");
        data.set_meta("http.method", req.method().as_str());
        data.set_meta("http.url", request_uri);
        // The local root is a top-level span, so it is not marked as measured.
        data.set_metric("_dd.profiling.enabled", 0.0);
        data.set_metric(TOP_LEVEL, 1.0);

        Some(self.start(
            data,
            started,
            Arc::new(Mutex::new(remote.trace)),
            remote.trace_id,
            remote.origin,
            Arc::new(remote.baggage),
        ))
    }

    pub(crate) fn start_span(&self, parent: &Span, name: String) -> Span {
        let parent = (&parent.0, parent.service());
        let (inner, (service, source)) = parent;
        let started = Instant::now();
        let mut data = new_span(name, now());
        data.trace_id = inner.trace_id.lower;
        data.parent_id = inner.span_id;
        data.service = service;
        data.service_source = source;
        data.set_metric(MEASURED, 1.0);

        self.start(
            data,
            started,
            inner.trace.clone(),
            inner.trace_id,
            inner.origin.clone(),
            inner.baggage.clone(),
        )
    }

    fn start(
        &self,
        mut data: SpanData,
        // Taken together with the start in `data`.
        started: Instant,
        shared: Arc<Mutex<Trace>>,
        trace_id: TraceId,
        origin: String,
        baggage: Arc<crate::propagator::Baggage>,
    ) -> Span {
        data.set_meta("language", LANGUAGE);

        // The services are compared before the mapping, the tags can change
        // them.
        if data.service.is_empty() {
            data.service.clone_from(&self.service);
        }
        if data.service == self.service {
            data.set_meta("version", imgproxy_base::VERSION);
        }
        if let Some(hostname) = &self.settings.hostname {
            data.set_meta("_dd.hostname", hostname);
        }
        for (key, value) in &self.settings.tags {
            data.set_meta(key.clone(), value);
        }
        data.set_meta("runtime-id", &self.runtime_id);
        if let Some(service) = self.settings.service_mapping.get(&data.service) {
            data.service.clone_from(service);
            data.service_source = SOURCE_MAPPING;
        }
        if data.service == self.service {
            data.set_meta("version", imgproxy_base::VERSION);
        }
        if !self.settings.env.is_empty() {
            data.set_meta("env", &self.settings.env);
        }

        let mut trace = lock(&shared);
        let index = trace.push(data.span_id);
        match trace.priority() {
            Some(priority) => data.set_metric(PRIORITY, priority as f64),
            None => self.sampler.sample(&mut data, &mut trace),
        }
        drop(trace);

        if data.metrics.get(TOP_LEVEL) == Some(&1.0) {
            data.set_metric(
                "_dd.trace_span_attribute_schema",
                self.settings.attribute_schema,
            );
        }
        data.set_metric("process_id", self.pid);

        Span::new(shared, trace_id, origin, baggage, index, started, data)
    }

    pub(crate) fn finish(&self, span: &Span) {
        let Some(mut data) = span.take() else {
            return;
        };
        let inner = &span.0;

        if !data.service_source.is_empty() && data.service != self.service {
            data.set_meta("_dd.svc_src", data.service_source);
        }
        data.duration = i64::try_from(inner.started.elapsed().as_nanos()).unwrap_or(i64::MAX);
        self.set_peer_service(&mut data);
        if !data.service.is_empty() && data.service.to_lowercase() != self.service.to_lowercase() {
            data.set_meta("_dd.base_service", &self.service);
        }

        let mut trace = lock(&inner.trace);
        if trace.root == Some(inner.span_id)
            && let Some(priority) = trace.priority()
        {
            data.set_metric(PRIORITY, priority as f64);
            trace.locked = true;
        }
        if inner.index == 0 {
            self.set_trace_tags(&mut data, &trace, inner.trace_id);
        }
        let chunk = trace.finish(inner.index, data);
        drop(trace);

        if let Some(chunk) = chunk {
            self.writer.push(chunk);
        }
    }

    /// Go `setPeerService`, without the defaults: they are not ported.
    fn set_peer_service(&self, data: &mut SpanData) {
        const PEER_SERVICE: &str = "peer.service";

        let Some(service) = data.meta.get(PEER_SERVICE).cloned() else {
            return;
        };
        data.set_meta("_dd.peer.service.source", PEER_SERVICE);
        if let Some(to) = self.settings.peer_service_mapping.get(&service) {
            data.set_meta("_dd.peer.service.remapped_from", service);
            data.set_meta(PEER_SERVICE, to);
        }
    }

    /// The first span of a chunk has the tags of the whole trace.
    fn set_trace_tags(&self, data: &mut SpanData, trace: &Trace, trace_id: TraceId) {
        for (key, value) in trace.tags.iter().chain(&trace.propagating) {
            data.set_meta(key.clone(), value);
        }
        for (key, value) in &self.settings.git_tags {
            data.set_meta(*key, value);
        }
        if trace_id.upper != 0 {
            data.set_meta(
                crate::trace::TRACE_ID_128,
                format!("{:016x}", trace_id.upper),
            );
        }
        if !self.process_tags.is_empty() {
            data.set_meta("_dd.tags.process", &self.process_tags);
        }
        data.set_meta("_dd.sdk.otlp_export", "false");
    }

    pub(crate) fn inject(&self, span: &Span, headers: &mut HeaderMap) {
        let inner = &span.0;
        let local = Local {
            trace_id: inner.trace_id,
            span_id: inner.span_id,
            origin: &inner.origin,
            baggage: &inner.baggage,
        };
        self.propagator
            .inject(&local, &mut lock(&inner.trace), headers);
    }
}

fn now() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_else(|_| {
            warn("the system clock is before 1970");
            std::time::Duration::ZERO
        });
    i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
}

fn new_span(name: impl Into<std::borrow::Cow<'static, str>>, start: i64) -> SpanData {
    let name = name.into();
    SpanData {
        resource: name.clone(),
        name,
        start,
        span_id: fastrand::u64(1..=i64::MAX as u64),
        ..SpanData::default()
    }
}

/// A random UUID (version 4).
fn uuid() -> String {
    let r = fastrand::u128(..);
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        r as u32,
        (r >> 32) as u16,
        (r >> 48) as u16 & 0xfff,
        (r >> 64) as u16 & 0x3fff | 0x8000,
        (r >> 80) as u64
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn makes_uuid() {
        let id = super::uuid();
        let lengths: Vec<usize> = id.split('-').map(str::len).collect();
        assert_eq!(lengths, [8, 4, 4, 4, 12]);
        assert_eq!(&id[14..15], "4");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"));
    }
}
