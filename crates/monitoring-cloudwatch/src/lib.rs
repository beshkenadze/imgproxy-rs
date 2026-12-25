//! Port of the Go package `monitoring/cloudwatch`: sends the gauges of
//! imgproxy to AWS CloudWatch. It has no request tracing.

mod config;

use std::error::Error as _;
use std::sync::Arc;
use std::time::Duration;

use aws_sdk_cloudwatch::Client;
use aws_sdk_cloudwatch::config::Region;
use aws_sdk_cloudwatch::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_cloudwatch::operation::RequestId;
use aws_sdk_cloudwatch::operation::put_metric_data::PutMetricDataError;
use aws_sdk_cloudwatch::types::{Dimension, MetricDatum, StandardUnit};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_env::Env;
use imgproxy_monitoring_stats::Stats;
use imgproxy_vips::stats as vips_stats;
use tokio::time::{Instant, MissedTickBehavior, interval_at, timeout};
use tokio_util::sync::CancellationToken;

pub use config::Config;

const PUT_METRICS_TIMEOUT: Duration = Duration::from_secs(30);

/// Used when neither the AWS settings nor the config name a region.
const DEFAULT_AWS_REGION: &str = "us-west-1";

#[derive(Clone, Debug)]
pub struct CloudWatch {
    cancel: CancellationToken,
}

impl CloudWatch {
    /// `None` if CloudWatch is not enabled. Starts the collector on the current
    /// tokio runtime. It ends when `ctx` is cancelled.
    pub async fn new(
        ctx: &CancellationToken,
        config: &Config,
        stats: Arc<Stats>,
        env: &Env,
    ) -> Result<Option<Self>> {
        if !config.enabled() {
            return Ok(None);
        }

        config.validate()?;

        let conf = imgproxy_aws::load_config(env)
            .await
            .map_err(|err| Error::text(format!("can't load CloudWatch config: {err}")))?;

        let mut builder = aws_sdk_cloudwatch::config::Builder::from(&conf);
        if !config.region.is_empty() {
            builder.set_region(Some(Region::new(config.region.clone())));
        } else if conf.region().is_none_or(|r| r.as_ref().is_empty()) {
            builder.set_region(Some(Region::from_static(DEFAULT_AWS_REGION)));
        }

        let cancel = ctx.child_token();
        let collector = Collector {
            client: Client::from_conf(builder.build()),
            namespace: config.namespace.clone(),
            dimension: Dimension::builder()
                .name("ServiceName")
                .value(&config.service_name)
                .build(),
            stats,
        };
        tokio::spawn(
            cancel
                .clone()
                .run_until_cancelled_owned(collector.run(config.metrics_interval)),
        );

        Ok(Some(Self { cancel }))
    }

    /// As in Go, does not send the last metrics.
    pub async fn stop(&self) {
        self.cancel.cancel();
    }
}

struct Collector {
    client: Client,
    namespace: String,
    dimension: Dimension,
    stats: Arc<Stats>,
}

impl Collector {
    async fn run(self, interval: Duration) {
        let mut tick = interval_at(Instant::now() + interval, interval);
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            tick.tick().await;

            let request = self
                .client
                .put_metric_data()
                .namespace(&self.namespace)
                .set_metric_data(Some(self.metrics()))
                .send();
            let err = match timeout(PUT_METRICS_TIMEOUT, request).await {
                Ok(Ok(_)) => continue,
                Ok(Err(err)) => describe(&err),
                Err(_) => "context deadline exceeded".to_owned(),
            };
            tracing::warn!(
                "can't send CloudWatch metrics: operation error CloudWatch: PutMetricData, {err}"
            );
        }
    }

    fn metrics(&self) -> Vec<MetricDatum> {
        use StandardUnit::{Bytes, Count, Percent};

        let stats = &self.stats;
        [
            ("Workers", Count, stats.workers_number as f64),
            ("RequestsInProgress", Count, stats.requests_in_progress()),
            ("ImagesInProgress", Count, stats.images_in_progress()),
            // Go sends the same value under both names.
            (
                "ConcurrencyUtilization",
                Percent,
                stats.workers_utilization(),
            ),
            ("WorkersUtilization", Percent, stats.workers_utilization()),
            ("VipsMemory", Bytes, vips_stats::memory()),
            ("VipsMaxMemory", Bytes, vips_stats::memory_highwater()),
            ("VipsAllocs", Count, vips_stats::allocs()),
        ]
        .into_iter()
        .map(|(name, unit, value)| {
            MetricDatum::builder()
                .dimensions(self.dimension.clone())
                .metric_name(name)
                .unit(unit)
                .value(value)
                .build()
        })
        .collect()
    }
}

/// The text of the Go SDK for an answer of the service, the chain of causes for
/// other errors: `SdkError` itself says only "service error".
fn describe(err: &SdkError<PutMetricDataError>) -> String {
    if let (Some(response), Some(code)) = (err.raw_response(), err.code()) {
        return format!(
            "https response error StatusCode: {}, RequestID: {}, api error {code}: {}",
            response.status().as_u16(),
            err.request_id().unwrap_or_default(),
            err.message().unwrap_or_default(),
        );
    }

    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(err) = source {
        text.push_str(": ");
        text.push_str(&err.to_string());
        source = err.source();
    }
    text
}
