use std::io;
use std::sync::Arc;

use bytes::Bytes;
use http::Response;
use http::header::{CONTENT_TYPE, HeaderMap};
use imgproxy_base::context::Context;
use imgproxy_base::errctx::{Error, Result};
use imgproxy_fetcher::{Body, CookieJar, Fetcher, Request, Url, content_length};
use imgproxy_imagetype::detect;
use imgproxy_meta::{Meta, url_origin};
use imgproxy_monitoring::{self as monitoring, Monitoring, SpanGuard, meta_key};
use tokio::fs::File;
use tokio::io::AsyncReadExt;

use crate::errors::wrap_download_error;
use crate::response_limit::limit_response_size;
use crate::{ImageData, base64};

#[derive(Clone, Default)]
pub struct DownloadOptions<'a> {
    pub header: HeaderMap,
    pub cookie_jar: Option<&'a (dyn CookieJar + Sync)>,
    /// 0 means no limit.
    pub max_src_file_size: i64,
}

/// Makes [`ImageData`] from its sources. A clone is cheap.
#[derive(Clone)]
pub struct Factory {
    fetcher: Fetcher,
    monitoring: Option<Arc<Monitoring>>,
}

impl Factory {
    pub fn new(fetcher: Fetcher, monitoring: Option<Arc<Monitoring>>) -> Self {
        Self {
            fetcher,
            monitoring,
        }
    }

    pub fn new_from_bytes(&self, data: impl Into<Bytes>) -> Result<ImageData> {
        let data = data.into();
        let format = detect(&data[..], "", "")?;

        Ok(ImageData::from_bytes_with_format(format, data))
    }

    pub async fn new_from_path(&self, path: &str) -> Result<ImageData> {
        let mut file = File::open(path)
            .await
            .map_err(|err| path_error("open", path, &err))?;

        let mut data = Vec::new();
        file.read_to_end(&mut data)
            .await
            .map_err(|err| path_error("read", path, &err))?;

        self.new_from_bytes(data)
    }

    pub fn new_from_base64(&self, encoded: &str) -> Result<ImageData> {
        self.new_from_bytes(base64::decode(encoded.as_bytes())?)
    }

    /// Downloads the whole image. Like Go, it returns the headers of the
    /// response also when it fails; they are empty if there is no response with
    /// an image.
    pub async fn download_sync(
        &self,
        ctx: &Context,
        meta: &Meta,
        image_url: &str,
        desc: &str,
        opts: DownloadOptions<'_>,
    ) -> (Result<ImageData>, HeaderMap) {
        let mut headers = HeaderMap::new();
        let max_size = opts.max_src_file_size;

        let result = async {
            let (meta, _span) = self.start_span(meta, image_url, desc);
            let (req, res) = self
                .send_request(ctx, &meta, image_url, opts, &mut headers)
                .await?;
            let _cancel = req.cancel_on_drop();

            let (ct, ext) = type_hints(&res);
            let data_len = content_length(&res);
            ImageData::from_reader_sync(res.into_body(), data_len, max_size, &ct, &ext).await
        };
        let result = result.await.map_err(|err| wrap_download_error(err, desc));

        (result, headers)
    }

    /// Starts the download and returns as soon as the format of the image is
    /// known. The download goes on in the background; [`ImageData::error`]
    /// tells if it fails. For the headers see [`Factory::download_sync`].
    pub async fn download_async(
        &self,
        ctx: &Context,
        meta: &Meta,
        image_url: &str,
        desc: &str,
        opts: DownloadOptions<'_>,
    ) -> (Result<ImageData>, HeaderMap) {
        let mut headers = HeaderMap::new();

        let result = async {
            let (meta, span) = self.start_span(meta, image_url, desc);
            let (req, res) = self
                .send_request(ctx, &meta, image_url, opts, &mut headers)
                .await?;

            let (ct, ext) = type_hints(&res);
            let data_len = content_length(&res);
            ImageData::from_reader_async(
                res.into_body(),
                data_len,
                &ct,
                &ext,
                desc,
                vec![
                    Box::new(move || {
                        let _ends_here = span;
                    }),
                    Box::new(move || req.cancel()),
                ],
            )
            .await
        };
        let result = result.await.map_err(|err| wrap_download_error(err, desc));

        (result, headers)
    }

    async fn send_request(
        &self,
        ctx: &Context,
        meta: &Meta,
        url: &str,
        mut opts: DownloadOptions<'_>,
        headers: &mut HeaderMap,
    ) -> Result<(Request, Response<Body>)> {
        if let Some(monitoring) = &self.monitoring {
            monitoring.inject_headers(meta, &mut opts.header);
        }

        let jar = opts.cookie_jar.map(|jar| jar as &dyn CookieJar);
        let req = self.fetcher.build_request(ctx, url, &opts.header, jar)?;

        let res = async {
            let res = req.fetch().await?;
            headers.clone_from(res.headers());

            limit_response_size(res, opts.max_src_file_size)
        };

        match res.await {
            Ok(res) => Ok((req, res)),
            Err(err) => {
                req.cancel();
                Err(err)
            }
        }
    }

    fn start_span(&self, ctx: &Meta, image_url: &str, desc: &str) -> (Meta, Option<SpanGuard>) {
        let Some(monitoring) = &self.monitoring else {
            return (ctx.clone(), None);
        };

        let mut span_meta = monitoring::Meta::new();
        span_meta.insert(
            meta_key(&format!("{desc} URL")),
            Arc::new(image_url.to_owned()),
        );
        span_meta.insert(
            meta_key(&format!("{desc} Origin")),
            Arc::new(url_origin(image_url)),
        );

        let (ctx, span) = monitoring.start_span(ctx, &format!("Downloading {desc}"), span_meta);
        (ctx, Some(span))
    }
}

/// The content type and the lowercase extension of the final URL.
fn type_hints(res: &Response<Body>) -> (String, String) {
    let ct = res
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let ext = res
        .extensions()
        .get::<Url>()
        .map(|url| path_ext(&url.path()).to_lowercase())
        .unwrap_or_default();

    (ct.to_owned(), ext)
}

/// Go `filepath.Ext`: unlike `Path::extension`, `.jpg` has an extension.
fn path_ext(path: &str) -> &str {
    let name = &path[path.rfind('/').map_or(0, |i| i + 1)..];
    name.rfind('.').map_or("", |i| &name[i..])
}

/// The text of a Go `fs.PathError`.
fn path_error(op: &str, path: &str, err: &io::Error) -> Error {
    Error::text(format!(
        "{op} {path}: {}",
        imgproxy_base::oserr::errno_text(err)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_ext_like_go() {
        for (path, ext) in [
            ("/a/b.JPG", ".JPG"),
            ("/a/b.tar.gz", ".gz"),
            ("/a.b/c", ""),
            ("/a/.jpg", ".jpg"),
            ("/a/b.", "."),
            ("", ""),
        ] {
            assert_eq!(path_ext(path), ext, "{path}");
        }
    }
}
