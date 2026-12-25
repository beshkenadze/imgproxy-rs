use std::sync::Arc;

use imgproxy_auximageprovider::Provider;
use imgproxy_base::errctx::Result;
use imgproxy_clientfeatures::Detector;
use imgproxy_conditionalheaders as conditionalheaders;
use imgproxy_cookies::Cookies;
use imgproxy_env::Env;
use imgproxy_errorreport::Reporter;
use imgproxy_fetcher::Fetcher;
use imgproxy_handlers::{ERR_CATEGORY_PATH_PARSING, ERR_CATEGORY_SECURITY, split_path_signature};
use imgproxy_handlers_stream as stream;
use imgproxy_imagedata as imagedata;
use imgproxy_meta::{KEY_IMAGE_URL, KEY_OPTIONS, KEY_SOURCE_IMAGE_ORIGIN, url_origin};
use imgproxy_monitoring::{Monitoring, Stats};
use imgproxy_options::{Options, keys};
use imgproxy_options_parser::Parser;
use imgproxy_processing::Processor;
use imgproxy_security::Checker;
use imgproxy_server::{Error, Request, ResponseWriter};
use imgproxy_workers::Workers;

use crate::Config;
use crate::request::ProcessingRequest;

/// The dependencies of the handler, which it shares with the application.
#[derive(Clone)]
pub struct HandlerContext {
    pub workers: Arc<Workers>,
    pub client_features_detector: Arc<Detector>,
    pub fallback_image: Option<Arc<dyn Provider>>,
    pub image_data_factory: imagedata::Factory,
    pub security: Arc<Checker>,
    pub options_parser: Arc<Parser>,
    pub processor: Arc<Processor>,
    pub cookies: Arc<Cookies>,
    pub monitoring: Arc<Monitoring>,
    pub error_reporter: Arc<Reporter>,
    pub conditional_headers: Arc<conditionalheaders::Factory>,
    pub fetcher: Fetcher,
}

/// Handles image processing requests.
pub struct Handler {
    ctx: HandlerContext,
    stream: stream::Handler,
    config: Config,
}

impl Handler {
    pub fn new(
        ctx: HandlerContext,
        stream: stream::Handler,
        config: Config,
        env: &Env,
    ) -> Result<Self> {
        config.validate(env)?;

        Ok(Self {
            ctx,
            stream,
            config,
        })
    }

    pub async fn execute(
        &self,
        req_id: &str,
        rw: &mut ResponseWriter,
        req: &Request,
    ) -> std::result::Result<(), Error> {
        let _in_progress = RequestInProgress::new(self.ctx.monitoring.stats());

        let ParsedRequest { image_url, opts } = self.parse_request(req)?;

        if opts.get_bool(keys::RAW, false) {
            return self
                .stream
                .execute(req, &image_url, req_id, &opts, rw)
                .await;
        }

        ProcessingRequest {
            ctx: &self.ctx,
            config: &self.config,
            ch: self.ctx.conditional_headers.new_request(req.head()),
            req_id,
            req,
            rw,
            opts,
            image_url,
        }
        .execute()
        .await
    }

    /// Extracts the image URL and the processing options from the request URL
    /// and verifies them.
    fn parse_request(&self, req: &Request) -> std::result::Result<ParsedRequest, Error> {
        let (path, signature) =
            split_path_signature(req).map_err(|err| Error::new(err, ERR_CATEGORY_PATH_PARSING))?;

        self.ctx
            .security
            .verify_signature(&signature, &path, None)
            .map_err(|err| Error::new(err, ERR_CATEGORY_SECURITY))?;

        let features = self.ctx.client_features_detector.features(req.headers());
        let (opts, image_url) = self
            .ctx
            .options_parser
            .parse_path(&path, Some(&features))
            .map_err(|err| Error::new(err, ERR_CATEGORY_PATH_PARSING))?;

        // Error reports and monitoring take these from the request.
        let meta = req.context().meta();
        meta.set(KEY_IMAGE_URL, image_url.clone());
        meta.set(KEY_SOURCE_IMAGE_ORIGIN, url_origin(&image_url));
        meta.set(KEY_OPTIONS, opts.clone());

        self.ctx
            .security
            .verify_source_url(&image_url, &self.ctx.fetcher.source_path(&image_url))
            .map_err(|err| Error::new(err, ERR_CATEGORY_SECURITY))?;

        Ok(ParsedRequest { image_url, opts })
    }
}

struct ParsedRequest {
    image_url: String,
    opts: Options,
}

struct RequestInProgress<'a>(&'a Stats);

impl<'a> RequestInProgress<'a> {
    fn new(stats: &'a Stats) -> Self {
        stats.inc_requests_in_progress();
        Self(stats)
    }
}

impl Drop for RequestInProgress<'_> {
    fn drop(&mut self) {
        self.0.dec_requests_in_progress();
    }
}
