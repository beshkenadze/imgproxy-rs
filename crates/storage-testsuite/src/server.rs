use std::convert::Infallible;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_util::{StreamExt, stream};
use http::header::{
    CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderMap, IF_MODIFIED_SINCE, IF_NONE_MATCH,
    LAST_MODIFIED, RANGE,
};
use http::{Request, Response};
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;

/// In the extensions of a response: wait before the response is sent.
#[derive(Clone, Copy)]
pub struct Delay(pub Duration);

/// In the extensions of a response: close the connection after the body, which
/// is shorter than the `Content-Length` header says.
#[derive(Clone, Copy)]
pub struct Truncated;

type Requests = Arc<Mutex<Vec<Request<Bytes>>>>;

/// An HTTP server on a free local port. It stops with the runtime of the test.
#[derive(Clone)]
pub struct Server {
    url: String,
    requests: Requests,
}

impl Server {
    pub async fn start(
        handler: impl Fn(&Request<Bytes>) -> Response<Bytes> + Send + Sync + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Requests::default();
        let handler = Arc::new(handler);

        let recorded = requests.clone();
        tokio::spawn(async move {
            while let Ok((conn, _)) = listener.accept().await {
                let (handler, recorded) = (handler.clone(), recorded.clone());
                let service = service_fn(move |req: Request<Incoming>| {
                    let (handler, recorded) = (handler.clone(), recorded.clone());
                    async move { answer(req, &*handler, &recorded).await }
                });

                tokio::spawn(async move {
                    // A truncated response is an error here.
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(conn), service)
                        .await;
                });
            }
        });

        Self { url, requests }
    }

    /// The URL without a slash at the end.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns the requests that came since the last call. Their URIs are as
    /// the client sent them.
    pub fn take_requests(&self) -> Vec<Request<Bytes>> {
        std::mem::take(&mut *self.requests.lock().unwrap())
    }
}

async fn answer(
    req: Request<Incoming>,
    handler: &impl Fn(&Request<Bytes>) -> Response<Bytes>,
    requests: &Requests,
) -> Result<Response<UnsyncBoxBody<Bytes, io::Error>>, Infallible> {
    let (parts, body) = req.into_parts();
    let body = body.collect().await.map(|b| b.to_bytes());
    let req = Request::from_parts(parts, body.unwrap_or_default());

    let mut res = handler(&req);
    requests.lock().unwrap().push(req);

    if let Some(Delay(delay)) = res.extensions().get().copied() {
        tokio::time::sleep(delay).await;
    }

    if !res.headers().contains_key(CONTENT_LENGTH) {
        let len = res.body().len();
        res.headers_mut().insert(CONTENT_LENGTH, len.into());
    }

    let is_truncated = res.extensions().get::<Truncated>().is_some();
    Ok(res.map(|data| {
        if !is_truncated {
            return Full::new(data).map_err(|err| match err {}).boxed_unsync();
        }

        let end = stream::once(async {
            // Lets the data out before the error closes the connection.
            tokio::time::sleep(Duration::from_millis(50)).await;
            Err(io::Error::other("truncated"))
        });
        StreamBody::new(stream::iter([Ok(Frame::data(data))]).chain(end)).boxed_unsync()
    }))
}

pub fn response(status: u16, body: impl Into<Bytes>) -> Response<Bytes> {
    let mut res = Response::new(body.into());
    *res.status_mut() = status.try_into().unwrap();
    res
}

/// An object as a storage server keeps it.
#[derive(Clone)]
pub struct Object {
    pub data: Bytes,
    pub etag: String,
    pub last_modified: String,
}

impl Object {
    pub fn new(data: impl Into<Bytes>) -> Self {
        Self {
            data: data.into(),
            etag: "\"0123456789abcdef\"".to_owned(),
            last_modified: "Wed, 21 Oct 2015 07:28:00 GMT".to_owned(),
        }
    }

    /// Answers a GET request: conditions first, then the range.
    pub fn serve(&self, req: &HeaderMap) -> Response<Bytes> {
        let get = |name| {
            req.get(name)
                .map(|v: &http::HeaderValue| v.to_str().unwrap())
        };

        let is_not_modified = match (get(IF_NONE_MATCH), get(IF_MODIFIED_SINCE)) {
            (Some(etag), _) => etag == self.etag,
            (_, Some(date)) => {
                httpdate::parse_http_date(date).unwrap()
                    >= httpdate::parse_http_date(&self.last_modified).unwrap()
            }
            _ => false,
        };

        let mut res = if is_not_modified {
            response(304, "")
        } else if let Some(range) = get(RANGE) {
            let (start, end) = range
                .strip_prefix("bytes=")
                .and_then(|r| r.split_once('-'))
                .unwrap();
            let last = self.data.len() - 1;
            let start: usize = start.parse().unwrap();
            let end = end.parse().unwrap_or(last).min(last);

            let mut res = response(206, self.data.slice(start..=end));
            let range = format!("bytes {start}-{end}/{}", self.data.len());
            res.headers_mut()
                .insert(CONTENT_RANGE, range.parse().unwrap());
            res
        } else {
            response(200, self.data.clone())
        };

        let headers = res.headers_mut();
        headers.insert(ETAG, self.etag.parse().unwrap());
        headers.insert(LAST_MODIFIED, self.last_modified.parse().unwrap());
        headers.insert(CONTENT_TYPE, "application/octet-stream".parse().unwrap());
        res
    }
}
