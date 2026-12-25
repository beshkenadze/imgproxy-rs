use std::sync::Arc;

use async_trait::async_trait;
use http::{HeaderMap, Response};
use imgproxy_base::errctx::Result;
use imgproxy_storage::{Body, Context, ObjectReader, Reader};

use crate::generichttp::HttpBody;
use crate::{Url, get_bucket_and_key};

/// A GET request. A `Host` header overrides the host of the URL, like
/// `http.Request.Host` in Go.
#[derive(Clone, Debug)]
pub struct Request {
    pub ctx: Context,
    pub url: Url,
    pub headers: HeaderMap,
}

/// Go `http.RoundTripper`: sends one request, without following redirects.
#[async_trait]
pub trait RoundTripper: Send + Sync {
    async fn round_trip(&self, req: &Request) -> Result<Response<Body>>;
}

/// Serves requests from a storage (Go `transport.RoundTripper`).
pub struct StorageRoundTripper {
    storage: Arc<dyn Reader>,
    query_separator: String,
}

impl StorageRoundTripper {
    pub fn new(storage: Arc<dyn Reader>, query_separator: impl Into<String>) -> Self {
        Self {
            storage,
            query_separator: query_separator.into(),
        }
    }
}

#[async_trait]
impl RoundTripper for StorageRoundTripper {
    async fn round_trip(&self, req: &Request) -> Result<Response<Body>> {
        let (container, key, query) = get_bucket_and_key(&req.url, &self.query_separator);

        let object = self
            .storage
            .get_object(&req.ctx, &req.headers, &container, &key, &query)
            .await?;

        Ok(object.response())
    }
}

/// A cloud storage. Go passes the context of the request to the client of the
/// storage, so the context limits the reading of the body too.
pub(crate) struct BoundToContext<S>(pub(crate) S);

#[async_trait]
impl<S: Reader> Reader for BoundToContext<S> {
    async fn get_object(
        &self,
        ctx: &Context,
        req_header: &HeaderMap,
        bucket: &str,
        key: &str,
        query: &str,
    ) -> Result<ObjectReader> {
        let storage = &self.0;
        let mut object = storage
            .get_object(ctx, req_header, bucket, key, query)
            .await?;

        object.body = object
            .body
            .map(|body| Box::new(HttpBody::new(body, ctx, false)) as Body);
        Ok(object)
    }
}
