//! Port of the Go `storage` package: the interface of the storages and the
//! object they return. `storage/common` is the [`common`] module.

pub mod common;
mod context;

use async_trait::async_trait;
use http::header::{CONTENT_LENGTH, HeaderMap, HeaderValue};
use http::{Response, StatusCode, Version};
use imgproxy_base::errctx::Result;
use imgproxy_httpheaders as httpheaders;
use tokio::io::AsyncRead;

pub use context::{Context, ContextError};

/// Go `io.ReadCloser`; dropping it closes it.
pub type Body = Box<dyn AsyncRead + Send + Unpin>;

pub fn empty_body() -> Body {
    Box::new(tokio::io::empty())
}

/// Go `storage.Reader`.
#[async_trait]
pub trait Reader: Send + Sync {
    /// Retrieves an object from the storage. A missing object is not an error
    /// but an [`ObjectReader`] with the status 404.
    async fn get_object(
        &self,
        ctx: &Context,
        req_header: &HeaderMap,
        bucket: &str,
        key: &str,
        query: &str,
    ) -> Result<ObjectReader>;
}

/// The result of a storage request in any state: success, error, not found.
pub struct ObjectReader {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Option<Body>,
    content_length: i64,
}

impl ObjectReader {
    fn new(status: StatusCode, headers: HeaderMap, body: Option<Body>) -> Self {
        Self {
            status,
            headers,
            body,
            content_length: -1,
        }
    }

    pub fn ok(headers: HeaderMap, body: Body) -> Self {
        Self::new(StatusCode::OK, headers, Some(body))
    }

    pub fn partial_content(headers: HeaderMap, body: Body) -> Self {
        Self::new(StatusCode::PARTIAL_CONTENT, headers, Some(body))
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::error(StatusCode::NOT_FOUND, message)
    }

    pub fn error(status: StatusCode, message: impl Into<String>) -> Self {
        let message = message.into();
        let content_length = message.len() as i64;

        let mut headers = HeaderMap::new();
        headers.insert(
            http::header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain"),
        );

        Self {
            content_length,
            ..Self::new(
                status,
                headers,
                Some(Box::new(std::io::Cursor::new(message.into_bytes()))),
            )
        }
    }

    /// Keeps only the headers that a Not Modified response needs.
    pub fn not_modified(headers: &HeaderMap) -> Self {
        let mut nm_headers = HeaderMap::new();
        httpheaders::copy(
            headers,
            &mut nm_headers,
            &[httpheaders::ETAG, httpheaders::LAST_MODIFIED],
        );

        Self::new(StatusCode::NOT_MODIFIED, nm_headers, None)
    }

    pub fn invalid_range() -> Self {
        Self::new(StatusCode::RANGE_NOT_SATISFIABLE, HeaderMap::new(), None)
    }

    /// The length of the body, -1 if it is unknown.
    pub fn content_length(&self) -> i64 {
        if self.content_length > 0 {
            return self.content_length;
        }

        content_length_header(&self.headers)
    }

    /// Go `ObjectReader.Response`.
    ///
    /// `http::Response` has no field for the length of the body, so a length
    /// known without the header goes to the `Content-Length` header.
    pub fn response(self) -> Response<Body> {
        let content_length = self.content_length();

        let mut res = Response::new(self.body.unwrap_or_else(empty_body));
        *res.status_mut() = self.status;
        *res.version_mut() = Version::HTTP_10;
        *res.headers_mut() = self.headers;
        res.extensions_mut().insert(FromStorage);

        if content_length > 0 {
            res.headers_mut()
                .insert(CONTENT_LENGTH, HeaderValue::from(content_length));
        }

        res
    }
}

/// Marks the response of a storage in its extensions.
#[derive(Clone)]
struct FromStorage;

/// Go `http.Response.ContentLength`: the length of the response body, -1 if it
/// is unknown.
pub fn content_length<B>(res: &Response<B>) -> i64 {
    // The header of an HTTP response without a body describes the omitted body.
    // For the response of a storage Go looks only at the header.
    let has_no_body = matches!(
        res.status(),
        StatusCode::NO_CONTENT | StatusCode::NOT_MODIFIED
    );
    if has_no_body && res.extensions().get::<FromStorage>().is_none() {
        return 0;
    }

    content_length_header(res.headers())
}

fn content_length_header(headers: &HeaderMap) -> i64 {
    headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(-1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_reader_content_length() {
        for (header, want) in [("12345", 12345), ("not-a-number", -1), ("", -1)] {
            let mut h = HeaderMap::new();
            if !header.is_empty() {
                h.insert(CONTENT_LENGTH, HeaderValue::from_static(header));
            }

            let r = ObjectReader::ok(h, empty_body());
            assert_eq!(r.content_length(), want, "{header:?}");
        }
    }

    #[test]
    fn error_response_knows_its_length() {
        let res = ObjectReader::not_found("not here").response();

        assert_eq!(res.status(), 404);
        assert_eq!(res.version(), Version::HTTP_10);
        assert_eq!(res.headers()["Content-Type"], "text/plain");
        assert_eq!(content_length(&res), 8);
    }

    #[test]
    fn not_modified_keeps_only_validators() {
        let mut h = HeaderMap::new();
        for (name, value) in [
            ("ETag", "a"),
            ("Last-Modified", "b"),
            ("Content-Length", "5"),
        ] {
            h.insert(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_static(value),
            );
        }

        let r = ObjectReader::not_modified(&h);
        assert_eq!(r.headers.len(), 2);
        assert_eq!(r.content_length(), -1);
        assert!(r.body.is_none());
    }

    #[test]
    fn length_of_a_response_without_a_body() {
        let res = ObjectReader::not_modified(&HeaderMap::new()).response();
        assert_eq!(content_length(&res), -1);

        // The response of an HTTP server.
        let mut res = Response::new(());
        *res.status_mut() = StatusCode::NOT_MODIFIED;
        assert_eq!(content_length(&res), 0);
        res.headers_mut()
            .insert(CONTENT_LENGTH, HeaderValue::from_static("5"));
        assert_eq!(content_length(&res), 0);
    }
}
