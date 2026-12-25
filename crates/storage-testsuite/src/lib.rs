//! Port of the Go `storage/testsuite` package: the tests that every storage
//! must pass, and the in-process HTTP server that the storage tests share.
//!
//! [`reader_tests!`] makes one test of every test of the Go suite.

mod server;

use std::sync::Arc;
use std::time::Duration;

use http::header::{
    CONTENT_LENGTH, CONTENT_RANGE, ETAG, HeaderMap, HeaderName, HeaderValue, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LAST_MODIFIED, RANGE,
};
use imgproxy_storage::{Context, ObjectReader, Reader};
use tokio::io::AsyncReadExt;

pub use server::{Delay, Object, Server, Truncated, response};

pub struct ReaderSuite {
    pub storage: Arc<dyn Reader>,
    pub container: String,
    pub object_key: String,
    pub data: Vec<u8>,
    /// For a storage that does not answer 206 to a range request.
    pub skip_partial_content_checks: bool,
}

/// The content of the object that a storage under test must serve.
pub fn test_data() -> Vec<u8> {
    (0..128u8).map(|i| i.wrapping_mul(37) ^ 0xa5).collect()
}

/// Expands to the tests of the suite. `$setup` is an async function that
/// returns a [`ReaderSuite`]; it runs once for every test.
#[macro_export]
macro_rules! reader_tests {
    ($setup:path) => {
        $crate::reader_tests!($setup:
            etag_enabled
            if_none_match_returns_304
            updated_etag_returns_200
            last_modified_enabled
            if_modified_since_returns_304
            updated_last_modified_returns_200
            range_request
            object_not_found
            container_not_found
        );
    };
    ($setup:path: $($test:ident)*) => {
        $(
            #[tokio::test]
            async fn $test() {
                $setup().await.$test().await;
            }
        )*
    };
}

impl ReaderSuite {
    async fn get_object(
        &self,
        container: &str,
        key: &str,
        header: Option<(HeaderName, &str)>,
    ) -> ObjectReader {
        let mut headers = HeaderMap::new();
        if let Some((name, value)) = header {
            headers.insert(name, HeaderValue::from_str(value).unwrap());
        }

        self.storage
            .get_object(&Context::default(), &headers, container, key, "")
            .await
            .unwrap()
    }

    pub async fn get(&self, header: Option<(HeaderName, &str)>) -> ObjectReader {
        self.get_object(&self.container, &self.object_key, header)
            .await
    }

    /// Requests the object without conditions and returns one of its headers.
    async fn header_of_ok(&self, name: HeaderName) -> String {
        let response = self.get(None).await;
        assert_eq!(response.status, 200);
        assert!(response.body.is_some());

        let value = header(&response, name);
        assert!(!value.is_empty());
        value
    }

    pub async fn etag_enabled(&self) {
        self.header_of_ok(ETAG).await;
    }

    pub async fn if_none_match_returns_304(&self) {
        let etag = self.header_of_ok(ETAG).await;
        let response = self.get(Some((IF_NONE_MATCH, &etag))).await;
        assert_eq!(response.status, 304);
    }

    pub async fn updated_etag_returns_200(&self) {
        let etag = self.header_of_ok(ETAG).await + "_wrong";
        let response = self.get(Some((IF_NONE_MATCH, &etag))).await;
        assert_eq!(response.status, 200);
        assert!(response.body.is_some());
    }

    pub async fn last_modified_enabled(&self) {
        self.header_of_ok(LAST_MODIFIED).await;
    }

    pub async fn if_modified_since_returns_304(&self) {
        let date = self.header_of_ok(LAST_MODIFIED).await;
        let response = self.get(Some((IF_MODIFIED_SINCE, &date))).await;
        assert_eq!(response.status, 304);
    }

    pub async fn updated_last_modified_returns_200(&self) {
        let date = self.header_of_ok(LAST_MODIFIED).await;
        let older = httpdate::parse_http_date(&date).unwrap() - Duration::from_secs(60);
        let older = httpdate::fmt_http_date(older);

        let response = self.get(Some((IF_MODIFIED_SINCE, &older))).await;
        assert_eq!(response.status, 200);
        assert!(response.body.is_some());
    }

    pub async fn range_request(&self) {
        let response = self.get(Some((RANGE, "bytes=10-19"))).await;

        if !self.skip_partial_content_checks {
            assert_eq!(response.status, 206);
            assert_eq!(
                header(&response, CONTENT_RANGE),
                format!("bytes 10-19/{}", self.data.len())
            );
        }

        assert_eq!(header(&response, CONTENT_LENGTH), "10");
        assert_eq!(read_all(response).await.unwrap(), self.data[10..20]);
    }

    pub async fn object_not_found(&self) {
        let response = self
            .get_object(&self.container, "nonexistent/object.png", None)
            .await;
        assert_eq!(response.status, 404);
    }

    pub async fn container_not_found(&self) {
        if self.container.is_empty() {
            return;
        }

        let response = self
            .get_object("nonexistent-container", &self.object_key, None)
            .await;
        assert_eq!(response.status, 404);
    }

    /// See [`require_denied_container_bypass_blocked`].
    pub async fn require_denied_container_bypass_blocked(
        &self,
        server: &Server,
        container: &str,
        new_storage: impl AsyncFn(Vec<String>) -> Arc<dyn Reader>,
        send: impl AsyncFn(Arc<dyn Reader>, String),
    ) {
        require_denied_container_bypass_blocked(
            server,
            container,
            &self.object_key,
            new_storage,
            send,
        )
        .await;
    }

    /// S3 and Swift answer 404 without a request to a key with a `.` or `..`
    /// segment and to such a container, because the HTTP client would resolve
    /// the segment and request another object, also one of a denied container.
    /// Go sends the path as it is. GCS and Azure escape the slashes of the key
    /// and do not use this check.
    pub async fn require_dot_segments_not_sent(&self, server: &Server) {
        server.take_requests();

        let container = self.container.as_str();
        for (container, key) in [
            (container, "a/./b"),
            (container, "."),
            (container, "a/."),
            (container, ".."),
            (container, "../denied/object"),
            (container, "a/../../denied/object"),
            (container, "a/.."),
            (".", "denied/object"),
            ("..", "denied/object"),
        ] {
            let response = self.get_object(container, key, None).await;
            assert_eq!(response.status, 404, "{container}/{key}");
            assert!(server.take_requests().is_empty(), "{container}/{key}");
        }

        // Not dot segments: the key itself has percent signs. They are escaped, so
        // that the HTTP client does not resolve the segment.
        for segment in ["%2e", "%2e%2e", ".%2e", "%2E."] {
            let key = format!("a/{segment}/b");
            self.get_object(&self.container, &key, None).await;
            let requests = server.take_requests();
            let path = requests[0].uri().path().replace("%2F", "/");
            let sent = format!("/a/{}/b", segment.replace('%', "%25"));
            assert!(path.ends_with(&sent), "{key}: {path}");
        }
    }
}

/// Checks that a storage with `container` in its denied list cannot be
/// tricked into reading from that container by special characters in the
/// name of the container.
///
/// The check is made on the requests that reach `server`. To make sure that
/// it sees them, the same probe first runs against a storage with an empty
/// denied list.
///
/// `send` requests a `test://` URL from the storage: [`send_direct`], or the
/// real transport.
pub async fn require_denied_container_bypass_blocked<S: Clone>(
    server: &Server,
    container: &str,
    key: &str,
    new_storage: impl AsyncFn(Vec<String>) -> S,
    send: impl AsyncFn(S, String),
) {
    let reached = || {
        server
            .take_requests()
            .iter()
            .any(|req| req.uri().path().split('/').any(|part| part == container))
    };

    let open = new_storage(Vec::new()).await;
    server.take_requests();
    send(open, format!("test://{container}/{key}")).await;
    assert!(reached(), "control: no request reached {container}");

    let storage = new_storage(vec![container.to_owned()]).await;
    for suffix in ["", "%3F", "%23", "%2F", "%2F..", "/"] {
        let url = format!("test://{container}{suffix}/{key}");
        server.take_requests();
        send(storage.clone(), url.clone()).await;
        assert!(!reached(), "{url}: a request reached the denied container");
    }
}

/// Splits the URL as the transport does and calls the storage. The response
/// does not matter, only the requests that the server sees.
pub async fn send_direct(storage: Arc<dyn Reader>, url: String) {
    // What `get_bucket_and_key` of the real transport restores: a `%2F` stays.
    let decode = |s: &str| {
        s.replace("%23", "#")
            .replace("%3F", "?")
            .replace("%25", "%")
    };
    let (container, key) = url
        .strip_prefix("test://")
        .and_then(|rest| rest.split_once('/'))
        .unwrap();

    let _ = storage
        .get_object(
            &Context::default(),
            &HeaderMap::new(),
            &decode(container),
            &decode(key.trim_start_matches('/')),
            "",
        )
        .await;
}

/// Returns a header of the response, or an empty string.
pub fn header(response: &ObjectReader, name: HeaderName) -> String {
    response
        .headers
        .get(name)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default()
}

pub async fn read_all(response: ObjectReader) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    response.body.unwrap().read_to_end(&mut data).await?;
    Ok(data)
}
