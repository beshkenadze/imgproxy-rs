//! Port of the Go `handlers/health` package.

use http::HeaderValue;
use imgproxy_base::errctx;
use imgproxy_httpheaders as httpheaders;
use imgproxy_server::{Error, Request, ResponseWriter, log_response};

/// Responds with 200 if libvips works, otherwise with 500.
pub async fn execute(req_id: &str, rw: &mut ResponseWriter, req: &Request) -> Result<(), Error> {
    let health = tokio::task::spawn_blocking(imgproxy_vips::health)
        .await
        .unwrap_or_else(|err| Err(errctx::Error::new(err)));

    let (status, msg) = match &health {
        Ok(()) => (200, "imgproxy is running"),
        Err(err) => {
            log_response(req_id, req, 500, Some(err), Vec::new());
            (500, "Error")
        }
    };

    let headers = rw.header();
    headers.insert(
        httpheaders::CONTENT_TYPE,
        HeaderValue::from_static("text/plain"),
    );
    headers.insert(
        httpheaders::CACHE_CONTROL,
        HeaderValue::from_static("no-cache"),
    );
    rw.write_header(status);
    let _ = rw.write(msg).await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::serve;

    #[tokio::test]
    async fn health_handler() {
        imgproxy_vips::init_for_tests();

        let res = serve(|req_id, rw, req| Box::pin(execute(req_id, rw, req))).await;

        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()[httpheaders::CONTENT_TYPE], "text/plain");
        assert_eq!(res.headers()[httpheaders::CACHE_CONTROL], "no-cache");
        assert_eq!(res.body(), "imgproxy is running");
    }
}
