use std::panic::resume_unwind;
use std::sync::Arc;

use http::{HeaderMap, HeaderValue};
use imgproxy_base::errctx::{self, Result};
use imgproxy_conditionalheaders as conditionalheaders;
use imgproxy_fetcher::NotModifiedError;
use imgproxy_handlers::{
    ERR_CATEGORY_DOWNLOAD, ERR_CATEGORY_IMAGE_DATA_SIZE, ERR_CATEGORY_IO,
    ERR_CATEGORY_PATH_PARSING, ERR_CATEGORY_PROCESSING, ERR_CATEGORY_QUEUE, ERR_CATEGORY_TIMEOUT,
    new_cant_load_error, new_cant_save_error, new_response_write_error,
};
use imgproxy_handlers_stream::options_log_value;
use imgproxy_httpheaders as httpheaders;
use imgproxy_imagedata::{DownloadOptions, ImageData};
use imgproxy_imagetype::Type;
use imgproxy_logger::{self as logger, Attr, Level};
use imgproxy_meta::KEY_OPTIONS;
use imgproxy_monitoring::{Meta, Stats, new_meta_from_context};
use imgproxy_options::{Options, keys};
use imgproxy_processing::ProcessingResult;
use imgproxy_server::{Error, Request, ResponseWriter, log_response};
use imgproxy_workers::{WorkerGuard, Workers};

use crate::{Config, HandlerContext};

/// The state of one request that is not raw (the Go `request`).
pub(crate) struct ProcessingRequest<'a> {
    pub(crate) ctx: &'a HandlerContext,
    pub(crate) config: &'a Config,
    pub(crate) ch: conditionalheaders::Request,
    pub(crate) req_id: &'a str,
    pub(crate) req: &'a Request,
    pub(crate) rw: &'a mut ResponseWriter,
    pub(crate) opts: Options,
    pub(crate) image_url: String,
}

impl ProcessingRequest<'_> {
    pub(crate) async fn execute(mut self) -> std::result::Result<(), Error> {
        let out_format = self.opts.get(keys::FORMAT, Type::Unknown);

        let can_save = matches!(out_format, Type::Unknown | Type::Svg)
            || imgproxy_vips::supports_save(out_format);
        if !can_save {
            return Err(Error::new(
                new_cant_save_error(out_format),
                ERR_CATEGORY_PATH_PARSING,
            ));
        }

        let _worker = self
            .acquire_worker()
            .await
            .map_err(|err| Error::new(err, ERR_CATEGORY_QUEUE))?;
        let _in_progress = ImageInProgress::new(self.ctx.monitoring.stats());

        let (fetched, origin_headers) = self.fetch_image().await;

        // The detection of the image type could take too long.
        if let Some(err) = self.req.context().check_timeout() {
            return Err(Error::new(err, ERR_CATEGORY_TIMEOUT));
        }

        if let Err(err) = &fetched
            && let Some(not_modified) = err.downcast_ref::<NotModifiedError>()
        {
            self.respond_with_not_modified(not_modified.headers());
            return Ok(());
        }

        self.rw.set_origin_headers(origin_headers.clone());
        self.ch.set_origin_headers(origin_headers);

        let (origin_data, status_code) = match fetched {
            Ok(data) => (data, 200),
            Err(err) => self
                .handle_download_error(err)
                .map_err(|err| Error::new(err, ERR_CATEGORY_DOWNLOAD))?,
        };

        if !imgproxy_vips::supports_load(origin_data.format()) {
            return Err(Error::new(
                new_cant_load_error(origin_data.format()),
                ERR_CATEGORY_PATH_PARSING,
            ));
        }

        let result = self.process_image(&origin_data).await;

        // A failed download can be the cause of the processing error.
        if let Some(err) = origin_data.error() {
            return Err(Error::new(
                self.wrap_downloading_error(err),
                ERR_CATEGORY_DOWNLOAD,
            ));
        }
        let result = result.map_err(|err| Error::new(err, ERR_CATEGORY_PROCESSING))?;

        self.write_debug_headers(&result, &origin_data).await?;
        self.respond_with_image(status_code, &result.out_data).await
    }

    async fn acquire_worker(&self) -> Result<WorkerGuard> {
        let ctx = self.req.context();
        let (_, _span) = self
            .ctx
            .monitoring
            .start_span(ctx.meta(), "Queue", Meta::new());

        acquire(&self.ctx.workers, ctx).await
    }

    /// Starts to download the source image. The headers of the response come
    /// with an error, too.
    async fn fetch_image(&self) -> (Result<ImageData>, HeaderMap) {
        let ctx = self.req.context();

        let mut header = HeaderMap::new();
        self.ch.inject_image_request_headers(&mut header);
        let jar = self.ctx.cookies.jar_from_request(self.req.head());

        let (data, headers) = self
            .ctx
            .image_data_factory
            .download_async(
                ctx.base(),
                ctx.meta(),
                &self.image_url,
                "source image",
                DownloadOptions {
                    header,
                    cookie_jar: jar.as_ref().map(|jar| jar as _),
                    max_src_file_size: self.ctx.security.max_src_file_size(&self.opts),
                },
            )
            .await;

        (
            data.map_err(|err| self.wrap_downloading_error(err)),
            headers,
        )
    }

    /// Returns the fallback image and the status to send with it, or `err` if
    /// there is no fallback image.
    fn handle_download_error(&mut self, err: errctx::Error) -> Result<(ImageData, u16)> {
        let Some((data, mut headers)) = self.fallback_image() else {
            return Err(err);
        };

        let meta = self.req.context().meta();
        self.ctx
            .monitoring
            .send_error(meta, ERR_CATEGORY_DOWNLOAD, &err);

        if err.should_report() {
            self.ctx.error_reporter.report(meta, &err);
        }

        logger::log(
            Level::Warn,
            "Could not load image. Using fallback image",
            vec![
                Attr::new("request_id", self.req_id),
                Attr::new("image_url", self.image_url.as_str()),
                Attr::new("error", err.to_string()),
            ],
        );

        let status_code = u16::try_from(self.config.fallback_image_http_code)
            .ok()
            .filter(|code| *code > 0)
            .unwrap_or_else(|| err.status_code());

        // The fallback image lives for exactly its own TTL.
        headers.remove(httpheaders::EXPIRES);
        headers.remove(httpheaders::LAST_MODIFIED);

        self.rw.set_origin_headers(headers);
        self.rw.set_is_fallback_image();

        Ok((data, status_code))
    }

    fn fallback_image(&self) -> Option<(ImageData, HeaderMap)> {
        match self.ctx.fallback_image.as_ref()?.get(&self.opts) {
            Ok(image) => Some(image),
            Err(err) => {
                tracing::warn!("{err}");

                let err = self.wrap_downloading_error(err);
                if err.should_report() {
                    self.ctx
                        .error_reporter
                        .report(self.req.context().meta(), &err);
                }
                None
            }
        }
    }

    async fn process_image(&self, origin_data: &ImageData) -> Result<ProcessingResult> {
        let ctx = self.req.context();
        let (meta, _span) = self.ctx.monitoring.start_span(
            ctx.meta(),
            "Processing image",
            new_meta_from_context(ctx.meta(), &[KEY_OPTIONS]),
        );

        let ctx = ctx.with_meta(meta);
        let processor = Arc::clone(&self.ctx.processor);
        let origin_data = origin_data.clone();
        let opts = self.opts.clone();

        let task =
            tokio::task::spawn_blocking(move || processor.process_image(&ctx, &origin_data, &opts));

        match task.await {
            Ok(result) => result,
            // The recovery of the server handles the panic, as in Go.
            Err(err) => match err.try_into_panic() {
                Ok(payload) => resume_unwind(payload),
                Err(err) => Err(errctx::Error::new(err)),
            },
        }
    }

    async fn write_debug_headers(
        &mut self,
        result: &ProcessingResult,
        origin_data: &ImageData,
    ) -> std::result::Result<(), Error> {
        if !self.config.enable_debug_headers {
            return Ok(());
        }

        let origin_size = origin_data.size_async().await;

        let header = self.rw.header();
        let mut set = |name: &'static str, value: i64| {
            header.insert(name, HeaderValue::from(value));
        };

        set(httpheaders::X_ORIGIN_WIDTH, result.origin_width);
        set(httpheaders::X_ORIGIN_HEIGHT, result.origin_height);
        set(httpheaders::X_RESULT_WIDTH, result.result_width);
        set(httpheaders::X_RESULT_HEIGHT, result.result_height);
        set(
            httpheaders::X_ORIGIN_CONTENT_LENGTH,
            origin_size.map_err(|err| Error::new(err, ERR_CATEGORY_IMAGE_DATA_SIZE))?,
        );

        Ok(())
    }

    fn respond_with_not_modified(&mut self, origin_headers: &HeaderMap) {
        const STATUS: u16 = 304;

        self.rw.set_origin_headers(origin_headers.clone());
        self.ch.set_origin_headers(origin_headers.clone());

        self.rw.set_expires(self.opts.get_time(keys::EXPIRES));
        self.ch.inject_user_response_headers(self.rw.header());
        self.ctx.client_features_detector.set_vary(self.rw.header());

        self.rw.write_header(STATUS);

        self.log_response(STATUS, None);
    }

    async fn respond_with_image(
        &mut self,
        status_code: u16,
        result_data: &ImageData,
    ) -> std::result::Result<(), Error> {
        let result_size = result_data
            .size_async()
            .await
            .map_err(|err| Error::new(err, ERR_CATEGORY_IMAGE_DATA_SIZE))?;

        self.rw.set_content_type(result_data.format().mime());
        self.rw.set_content_length(result_size);
        self.rw.set_content_disposition(
            &self.ctx.fetcher.source_path(&self.image_url),
            &self.opts.get_string(keys::FILENAME, ""),
            result_data.format().ext(),
            "",
            self.opts.get_bool(keys::RETURN_ATTACHMENT, false),
        );
        self.rw.set_expires(self.opts.get_time(keys::EXPIRES));
        self.rw.set_canonical(&self.image_url);

        self.ctx.client_features_detector.set_vary(self.rw.header());
        self.ch.inject_user_response_headers(self.rw.header());

        self.rw.write_header(status_code);

        let err = copy_image(result_data, self.rw)
            .await
            .err()
            .map(new_response_write_error);

        if self.config.report_io_errors
            && let Some(err) = err
        {
            return Err(Error::new(err, ERR_CATEGORY_IO));
        }

        self.log_response(status_code, err.as_ref());
        Ok(())
    }

    fn log_response(&self, status_code: u16, err: Option<&errctx::Error>) {
        log_response(
            self.req_id,
            self.req,
            status_code,
            err,
            vec![
                Attr::new("image_url", self.image_url.as_str()),
                Attr::new("processing_options", options_log_value(&self.opts)),
            ],
        );
    }

    fn wrap_downloading_error(&self, err: errctx::Error) -> errctx::Error {
        if self.config.report_downloading_errors {
            err.with_should_report(true)
        } else {
            err
        }
    }
}

async fn copy_image(data: &ImageData, rw: &mut ResponseWriter) -> Result<()> {
    let mut chunks = data.chunks();
    while let Some(chunk) = chunks.next().await? {
        rw.write(chunk).await?;
    }
    Ok(())
}

struct ImageInProgress<'a>(&'a Stats);

impl<'a> ImageInProgress<'a> {
    fn new(stats: &'a Stats) -> Self {
        stats.inc_images_in_progress();
        Self(stats)
    }
}

impl Drop for ImageInProgress<'_> {
    fn drop(&mut self) {
        self.0.dec_images_in_progress();
    }
}

/// Go `semaphore.Weighted.Acquire` fails for a context that is already done,
/// even when a worker is free, so the context is polled first.
async fn acquire(workers: &Workers, ctx: &imgproxy_server::Context) -> Result<WorkerGuard> {
    let acquired = tokio::select! {
        biased;
        () = ctx.cancelled() => Err(errctx::Error::new(
            ctx.err().unwrap_or(imgproxy_server::ContextError::Canceled),
        )),
        acquired = workers.acquire() => acquired,
    };

    acquired.map_err(|err| ctx.check_timeout().unwrap_or(err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelled_request_gets_no_worker() {
        let workers = Workers::new(&imgproxy_workers::Config {
            requests_queue_size: 0,
            workers_number: 1,
        })
        .unwrap();

        let ctx = imgproxy_server::Context::background();
        ctx.cancel();
        let err = acquire(&workers, &ctx).await.unwrap_err();
        assert!(imgproxy_server::is_canceled(&err));

        // The worker is still free.
        let ctx = imgproxy_server::Context::background();
        assert!(acquire(&workers, &ctx).await.is_ok());
    }
}
