use http::HeaderMap;
use imgproxy_base::context::Context;
use imgproxy_base::errctx::Result;
use imgproxy_imagedata::{DownloadOptions, Factory, ImageData};
use imgproxy_meta::Meta;
use imgproxy_options::Options;

use crate::{Provider, StaticConfig};

/// Always gives the same image, which it keeps in memory.
#[derive(Debug)]
pub struct StaticProvider {
    data: ImageData,
    headers: HeaderMap,
}

impl Provider for StaticProvider {
    fn get(&self, _opts: &Options) -> Result<(ImageData, HeaderMap)> {
        Ok((self.data.clone(), self.headers.clone()))
    }
}

/// Loads the image that `c` describes. Returns `None` if it describes none.
pub async fn new_static_provider(
    ctx: &Context,
    meta: &Meta,
    c: &StaticConfig,
    desc: &str,
    idf: &Factory,
) -> Result<Option<StaticProvider>> {
    let mut headers = HeaderMap::new();

    let data = if !c.base64_data.is_empty() {
        idf.new_from_base64(&c.base64_data)?
    } else if !c.path.is_empty() {
        idf.new_from_path(&c.path).await?
    } else if !c.url.is_empty() {
        let (data, download_headers) = idf
            .download_sync(ctx, meta, &c.url, desc, DownloadOptions::default())
            .await;
        headers = download_headers;
        data?
    } else {
        return Ok(None);
    };

    Ok(Some(StaticProvider { data, headers }))
}
