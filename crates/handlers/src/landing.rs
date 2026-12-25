//! Port of the Go `handlers/landing` package.

use http::HeaderValue;
use imgproxy_httpheaders as httpheaders;
use imgproxy_server::{Error, Request, ResponseWriter};

static BODY: &str = include_str!("landing.html");

pub async fn execute(_req_id: &str, rw: &mut ResponseWriter, _req: &Request) -> Result<(), Error> {
    rw.header().insert(
        httpheaders::CONTENT_TYPE,
        HeaderValue::from_static("text/html"),
    );
    rw.write_header(200);
    let _ = rw.write(BODY).await;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::serve;

    #[tokio::test]
    async fn landing_handler() {
        let res = serve(|req_id, rw, req| Box::pin(execute(req_id, rw, req))).await;

        assert_eq!(res.status(), 200);
        assert_eq!(res.headers()[httpheaders::CONTENT_TYPE], "text/html");
        assert_eq!(res.body(), BODY);
    }
}
