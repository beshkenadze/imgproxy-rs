use std::sync::Arc;
use std::time::Duration;

use imgproxy_auximageprovider::{Provider, StaticConfig, new_static_provider};
use imgproxy_base::context::Context;
use imgproxy_base::errctx::Result;
use imgproxy_clientfeatures::Detector;
use imgproxy_conditionalheaders as conditionalheaders;
use imgproxy_cookies::Cookies;
use imgproxy_env::Env;
use imgproxy_errorreport::Reporter;
use imgproxy_fetcher::Fetcher;
use imgproxy_handlers::{health, landing};
use imgproxy_handlers_processing::{Handler, HandlerContext};
use imgproxy_handlers_stream as stream_handler;
use imgproxy_imagedata as imagedata;
use imgproxy_meta::Meta;
use imgproxy_monitoring::Monitoring;
use imgproxy_options_parser::Parser;
use imgproxy_processing::Processor;
use imgproxy_security::Checker;
use imgproxy_server::reuseport::Addr;
use imgproxy_server::{Router, Server, route_handler};
use imgproxy_workers::Workers;
use tokio::sync::oneshot;
use tokio::task::spawn_blocking;
use tokio::time::{Instant, interval_at};

use crate::Config;

const FAVICON_PATH: &str = "/favicon.ico";
const HEALTH_PATH: &str = "/health";
const WELL_KNOWN_PATH: &str = "/.well-known/*";

/// All the components of the application.
pub struct Imgproxy {
    config: Config,
    /// For the descriptors: they log the values of the variables.
    env: Env,
    monitoring: Arc<Monitoring>,
    error_reporter: Arc<Reporter>,
    processing: Arc<Handler>,
}

impl Imgproxy {
    /// `ctx` limits the downloads of the watermark and of the fallback image, and
    /// the metrics for CloudWatch.
    pub async fn new(ctx: &Context, config: Config, env: &Env) -> Result<Self> {
        config.validate()?;

        let monitoring = Arc::new(
            Monitoring::new(
                ctx.token(),
                &config.monitoring,
                config.workers.workers_number,
                env,
            )
            .await?,
        );
        let error_reporter = Arc::new(Reporter::new(&config.error_report, env)?);
        let security = Arc::new(Checker::new(config.security.clone(), env)?);
        let fetcher = Fetcher::new(config.fetcher.clone(), env).await?;
        let image_data_factory =
            imagedata::Factory::new(fetcher.clone(), Some(Arc::clone(&monitoring)));
        let conditional_headers = Arc::new(conditionalheaders::Factory::new(
            config.conditional_headers.clone(),
        )?);
        let client_features_detector = Arc::new(Detector::new(config.client_features.clone()));

        let fallback_image =
            static_image(ctx, &config.fallback_image, "fallback", &image_data_factory).await?;
        let watermark_image = static_image(
            ctx,
            &config.watermark_image,
            "watermark",
            &image_data_factory,
        )
        .await?;

        let workers = Arc::new(Workers::new(&config.workers)?);
        let processor = Arc::new(Processor::new(
            config.processing.clone(),
            Arc::clone(&security),
            watermark_image,
        )?);
        let options_parser = Arc::new(Parser::new(config.options_parser.clone(), env)?);
        let cookies = Arc::new(Cookies::new(config.cookies.clone())?);

        let stream = stream_handler::Handler::new(
            fetcher.clone(),
            Arc::clone(&cookies),
            Arc::clone(&monitoring),
            config.handlers.stream.clone(),
            env,
        )?;
        let processing = Handler::new(
            HandlerContext {
                workers,
                client_features_detector,
                fallback_image,
                image_data_factory,
                security,
                options_parser,
                processor,
                cookies,
                monitoring: Arc::clone(&monitoring),
                error_reporter: Arc::clone(&error_reporter),
                conditional_headers,
                fetcher,
            },
            stream,
            config.handlers.processing.clone(),
            env,
        )?;

        Ok(Self {
            config,
            env: env.clone(),
            monitoring,
            error_reporter,
            processing: Arc::new(processing),
        })
    }

    /// Sets up the routes and their middlewares.
    pub fn build_router(&self) -> Result<Router> {
        let mut r = Router::new(
            self.config.server.clone(),
            Arc::clone(&self.monitoring),
            Arc::clone(&self.error_reporter),
            &self.env,
        )?;

        let landing = route_handler(|req_id, rw, req| Box::pin(landing::execute(req_id, rw, req)));
        let health = route_handler(|req_id, rw, req| Box::pin(health::execute(req_id, rw, req)));

        r.get("/", landing.clone(), &[]);
        r.get("", landing, &[]);

        r.get(FAVICON_PATH, Router::not_found_handler(), &[])
            .silent();
        r.get(HEALTH_PATH, health.clone(), &[]).silent();
        r.get(WELL_KNOWN_PATH, Router::not_found_handler(), &[])
            .silent();

        let health_check_path = &self.config.server.health_check_path;
        if !health_check_path.is_empty() {
            r.get(health_check_path, health, &[]).silent();
        }

        let processing = Arc::clone(&self.processing);
        r.get(
            "/*",
            route_handler(move |req_id, rw, req| {
                let processing = Arc::clone(&processing);
                Box::pin(async move { processing.execute(req_id, rw, req).await })
            }),
            &[
                Router::with_secret,
                Router::with_cors,
                Router::with_panic,
                Router::with_report_error,
                Router::with_monitoring,
            ],
        );

        r.head("/*", Router::ok_handler(), &[Router::with_cors]);
        r.options("/*", Router::ok_handler(), &[Router::with_cors]);

        Ok(r)
    }

    /// Runs the server until `ctx` ends or the server fails, then stops it
    /// gracefully. `has_started` gets the address of the running server.
    pub async fn start_server(
        &self,
        ctx: &Context,
        has_started: Option<oneshot::Sender<Addr>>,
    ) -> Result<()> {
        let cancel = ctx.token().child_token();

        self.monitoring.start_prometheus(cancel.clone())?;

        let server = Server::start(cancel.clone(), Arc::new(self.build_router()?))?;

        if let Some(has_started) = has_started {
            // Go would block here; a caller that has gone needs no address.
            let _ = has_started.send(server.addr.clone());
        }

        tokio::select! {
            () = cancel.cancelled() => {}
            () = self.run_memory_ticker() => {}
        }

        server.shutdown().await;
        Ok(())
    }

    /// Stops monitoring and error reporting. Dropping the instance closes the
    /// watermark and the fallback image.
    pub async fn close(self) {
        self.monitoring.stop().await;

        // Blocks until the reports are sent. A panic there stays there.
        let reporter = self.error_reporter;
        let _ = spawn_blocking(move || reporter.close()).await;
    }

    /// Periodically frees memory and logs its use, if configured. Never ends.
    async fn run_memory_ticker(&self) {
        let period: Duration = self.config.server.free_memory_interval.unsigned_abs();
        let mut ticker = interval_at(Instant::now() + period, period);

        loop {
            ticker.tick().await;
            imgproxy_memory::free();

            if self.config.server.log_mem_stats {
                imgproxy_memory::log_stats();
            }
        }
    }
}

async fn static_image(
    ctx: &Context,
    config: &StaticConfig,
    desc: &str,
    factory: &imagedata::Factory,
) -> Result<Option<Arc<dyn Provider>>> {
    let provider = new_static_provider(ctx, &Meta::background(), config, desc, factory).await?;

    Ok(provider.map(|provider| Arc::new(provider) as _))
}
