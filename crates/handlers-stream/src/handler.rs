use std::sync::Arc;

use bytes::BytesMut;
use http::{HeaderMap, Response};
use imgproxy_base::errctx;
use imgproxy_cookies::Cookies;
use imgproxy_env::Env;
use imgproxy_fetcher::{Body, CookieJar, Fetcher, content_length};
use imgproxy_httpheaders as httpheaders;
use imgproxy_logger::Attr;
use imgproxy_monitoring::{Meta, Monitoring, Stats};
use imgproxy_options::{Options, keys};
use imgproxy_responsewriter::WriteError;
use imgproxy_server::{Error, Request, ResponseWriter, abort_handler, log_response};
use tokio::io::AsyncReadExt;

use crate::{Config, options_log_value};

const STREAM_BUFFER_SIZE: usize = 4096;
const MAX_STREAM_BUFFER_SIZE: usize = 64 * 1024;

const ERR_CATEGORY_STREAMING: &str = "streaming";

/// Streams source images to the client as they are.
pub struct Handler {
    fetcher: Fetcher,
    cookies: Arc<Cookies>,
    monitoring: Arc<Monitoring>,
    config: Config,
}

impl Handler {
    pub fn new(
        fetcher: Fetcher,
        cookies: Arc<Cookies>,
        monitoring: Arc<Monitoring>,
        config: Config,
        env: &Env,
    ) -> errctx::Result<Self> {
        config.validate(env)?;

        Ok(Self {
            fetcher,
            cookies,
            monitoring,
            config,
        })
    }

    /// Streams the image from `image_url` to `rw`. An error means that nothing
    /// is written yet.
    ///
    /// # Panics
    ///
    /// Calls [`abort_handler`] if the source or the client fails after the
    /// start of the response.
    pub async fn execute(
        &self,
        user_request: &Request,
        image_url: &str,
        req_id: &str,
        o: &Options,
        rw: &mut ResponseWriter,
    ) -> Result<(), Error> {
        let _in_progress = ImageInProgress::new(self.monitoring.stats());
        let ctx = user_request.context();
        let (_, _span) = self
            .monitoring
            .start_span(ctx.meta(), "Streaming image", Meta::new());

        let mut request_headers = HeaderMap::new();
        httpheaders::copy_from_request(
            user_request.head(),
            &mut request_headers,
            &self.config.passthrough_request_headers,
        );
        let jar = self.cookies.jar_from_request(user_request.head());

        let request = self
            .fetcher
            .build_request(
                ctx.base(),
                image_url,
                &request_headers,
                jar.as_ref().map(|jar| jar as &dyn CookieJar),
            )
            .map_err(streaming_error)?;

        // Go `defer r.Cancel()`. The source connection is released when the
        // response is dropped, also by a panic.
        let _cancel = request.cancel_on_drop();
        let mut res = request.send().await.map_err(streaming_error)?;
        let status = res.status().as_u16();

        rw.set_origin_headers(res.headers().clone());
        rw.passthrough(&self.config.passthrough_response_headers);
        let length = content_length(&res);
        rw.set_content_length(length);
        rw.set_canonical(image_url);
        rw.set_expires(o.get_time(keys::EXPIRES));
        self.set_content_disposition(image_url, &res, o, rw);

        rw.write_header(status);

        let copied = copy_body(res.body_mut(), length, rw).await;

        log_response(
            req_id,
            user_request,
            status,
            None,
            vec![
                Attr::new("image_url", image_url),
                Attr::new("processing_options", options_log_value(o)),
            ],
        );

        if copied.is_err() {
            abort_handler();
        }
        Ok(())
    }

    fn set_content_disposition(
        &self,
        image_url: &str,
        res: &Response<Body>,
        o: &Options,
        rw: &mut ResponseWriter,
    ) {
        if !res.status().is_success() {
            return;
        }

        let content_type = res
            .headers()
            .get(httpheaders::CONTENT_TYPE)
            .map(|value| String::from_utf8_lossy(value.as_bytes()))
            .unwrap_or_default();

        rw.set_content_disposition(
            &self.fetcher.source_path(image_url),
            &o.get_string(keys::FILENAME, ""),
            "",
            &content_type,
            o.get_bool(keys::RETURN_ATTACHMENT, false),
        );
    }
}

/// The source or the client failed in the middle of the body. As in Go, the
/// reason is not logged.
struct CopyFailed;

async fn copy_body(
    body: &mut Body,
    length: i64,
    rw: &mut ResponseWriter,
) -> Result<(), CopyFailed> {
    let mut buf = BytesMut::new();
    let mut remaining = length.max(0) as u64;

    loop {
        // Each write crosses a bounded channel. Let a ready source supply
        // several 4 KiB blocks at once, without waiting to fill the buffer.
        if buf.capacity() < STREAM_BUFFER_SIZE {
            buf.reserve(
                remaining.clamp(STREAM_BUFFER_SIZE as u64, MAX_STREAM_BUFFER_SIZE as u64) as usize,
            );
        }
        let n = body.read_buf(&mut buf).await.map_err(|_| CopyFailed)?;
        if n == 0 {
            return Ok(());
        }
        remaining = remaining.saturating_sub(n as u64);

        match rw.write(buf.split()).await {
            Ok(()) => {}
            // Some statuses, like 304, have no body.
            Err(WriteError::BodyNotAllowed) => return Ok(()),
            Err(_) => return Err(CopyFailed),
        }
    }
}

fn streaming_error(err: errctx::Error) -> Error {
    Error::new(err, ERR_CATEGORY_STREAMING)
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
