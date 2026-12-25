use std::sync::Arc;

use async_trait::async_trait;
use http::header::{CONTENT_TYPE, ETAG, HeaderValue};
use http::{HeaderMap, Response};
use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_fetcher_transport::{
    Body, Config, Context, Request, RoundTripper, StorageRoundTripper, Transport, Url, escape_url,
};
use imgproxy_storage::{ObjectReader, Reader};
use tokio::io::AsyncReadExt;

struct MockStorage(fn(&str, &str, &str) -> ObjectReader);

#[async_trait]
impl Reader for MockStorage {
    async fn get_object(
        &self,
        _ctx: &Context,
        _req_header: &HeaderMap,
        bucket: &str,
        key: &str,
        query: &str,
    ) -> Result<ObjectReader> {
        Ok((self.0)(bucket, key, query))
    }
}

async fn round_trip(rt: &dyn RoundTripper, url: &str) -> Result<Response<Body>> {
    rt.round_trip(&Request {
        ctx: Context::default(),
        url: Url::parse(&escape_url(url)).unwrap(),
        headers: HeaderMap::new(),
    })
    .await
}

fn storage_round_tripper(f: fn(&str, &str, &str) -> ObjectReader) -> StorageRoundTripper {
    StorageRoundTripper::new(Arc::new(MockStorage(f)), "?")
}

#[tokio::test]
async fn round_tripper_success() {
    let rt = storage_round_tripper(|bucket, key, query| {
        assert_eq!(
            (bucket, key, query),
            ("test-bucket", "test-key", "version=123")
        );

        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("image/png"));
        headers.insert(ETAG, HeaderValue::from_static("test-etag"));
        ObjectReader::ok(headers, Box::new(&b"test data"[..]))
    });

    let res = round_trip(&rt, "s3://test-bucket/test-key?version=123")
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.headers()[CONTENT_TYPE], "image/png");
    assert_eq!(res.headers()[ETAG], "test-etag");

    let mut data = Vec::new();
    res.into_body().read_to_end(&mut data).await.unwrap();
    assert_eq!(data, b"test data");
}

#[tokio::test]
async fn round_tripper_not_found() {
    let rt = storage_round_tripper(|_, _, _| ObjectReader::not_found("object not found"));

    let res = round_trip(&rt, "s3://bucket/key").await.unwrap();
    assert_eq!(res.status(), 404);
}

#[tokio::test]
async fn transport_dispatches_by_scheme() {
    let transport = Transport::new(&Config::default(), &Env::default())
        .await
        .unwrap();
    assert!(transport.is_protocol_registered("http"));
    assert!(transport.is_protocol_registered("https"));
    assert!(!transport.is_protocol_registered("local"));

    let err = round_trip(&transport, "s3://bucket/key")
        .await
        .err()
        .unwrap();
    assert_eq!(err.to_string(), "unsupported protocol scheme \"s3\"");

    let rt = storage_round_tripper(|_, _, _| ObjectReader::not_found(""));
    transport.register_protocol("s3", Arc::new(rt));
    let res = round_trip(&transport, "s3://bucket/key").await.unwrap();
    assert_eq!(res.status(), 404);
}
