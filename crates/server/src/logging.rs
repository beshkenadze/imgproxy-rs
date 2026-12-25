use imgproxy_base::errctx;
use imgproxy_logger::{Attr, Level, format_duration, log};

use crate::Request;

pub fn log_request(req_id: &str, req: &Request) {
    let (level, msg, attrs) = request_record(req_id, req);
    log(level, msg, attrs);
}

/// `additional` goes after the standard attributes.
pub fn log_response(
    req_id: &str,
    req: &Request,
    status: u16,
    err: Option<&errctx::Error>,
    additional: Vec<Attr>,
) {
    let (level, msg, attrs) = response_record(req_id, req, status, err, additional);
    log(level, msg, attrs);
}

fn request_record(req_id: &str, req: &Request) -> (Level, String, Vec<Attr>) {
    (
        Level::Info,
        format!("Started {}", req.request_uri),
        vec![
            Attr::new("request_id", req_id),
            Attr::new("method", req.method().as_str()),
            Attr::new("client_ip", req.client_ip()),
        ],
    )
}

fn response_record(
    req_id: &str,
    req: &Request,
    status: u16,
    err: Option<&errctx::Error>,
    additional: Vec<Attr>,
) -> (Level, String, Vec<Attr>) {
    let level = if status >= 500 || err.is_some_and(|err| err.status_code() >= 500) {
        Level::Error
    } else if status >= 400 {
        Level::Warn
    } else {
        Level::Info
    };

    let mut attrs = vec![
        Attr::new("request_id", req_id),
        Attr::new("method", req.method().as_str()),
        Attr::new("status", i64::from(status)),
        Attr::new("client_ip", req.client_ip()),
    ];

    if let Some(err) = err {
        attrs.push(Attr::new("error", err));

        if level >= Level::Error
            && let Some(stack) = captured_stack(err)
        {
            attrs.push(Attr::new("stack", stack));
        }
    }

    attrs.extend(additional);

    let duration = format_duration(req.context().request_duration());
    (
        level,
        format!("Completed in {duration} {}", req.request_uri),
        attrs,
    )
}

/// The stack of `err`. Rust captures it only if `RUST_BACKTRACE` or
/// `RUST_LIB_BACKTRACE` is set.
pub(crate) fn captured_stack(err: &errctx::Error) -> Option<String> {
    let stack = err.format_stack();

    let is_missing =
        stack.is_empty() || stack == "disabled backtrace" || stack == "unsupported backtrace";
    (!is_missing).then_some(stack)
}

#[cfg(test)]
mod tests {
    use imgproxy_logger::Value;

    use super::*;
    use crate::Context;

    fn request() -> Request {
        let head = http::Request::get("/unsafe/a%20b?c=d").body(()).unwrap();
        Request::new(head, "[::1]:1234".to_owned(), Context::background()).unwrap()
    }

    fn keys(attrs: &[Attr]) -> Vec<&str> {
        attrs
            .iter()
            .map(|attr| attr.key.as_ref())
            .filter(|key| *key != "stack")
            .collect()
    }

    #[test]
    fn request_line() {
        let (level, msg, attrs) = request_record("id", &request());

        assert_eq!(level, Level::Info);
        assert_eq!(msg, "Started /unsafe/a%20b?c=d");
        assert_eq!(
            attrs,
            [
                Attr::new("request_id", "id"),
                Attr::new("method", "GET"),
                Attr::new("client_ip", "::1"),
            ]
        );
    }

    #[test]
    fn response_line() {
        let additional = vec![Attr::new("image_url", "http://x")];
        let (level, msg, attrs) = response_record("id", &request(), 200, None, additional);

        assert_eq!(level, Level::Info);
        assert_eq!(msg, "Completed in 0s /unsafe/a%20b?c=d");
        assert_eq!(attrs[2], Attr::new("status", 200_i64));
        assert_eq!(
            keys(&attrs),
            ["request_id", "method", "status", "client_ip", "image_url"]
        );
    }

    #[test]
    fn response_line_with_error() {
        let err = errctx::Error::text("boom").with_docs_url("https://docs");
        let additional = vec![Attr::new("image_url", "http://x")];
        // The status of the error counts, too.
        let (level, _, attrs) = response_record("id", &request(), 200, Some(&err), additional);

        assert_eq!(level, Level::Error);
        assert!(
            matches!(&attrs[4].value, Value::ErrorWithDocs { message, .. } if message == "boom")
        );
        assert_eq!(
            keys(&attrs),
            [
                "request_id",
                "method",
                "status",
                "client_ip",
                "error",
                "image_url"
            ]
        );

        let err = err.with_status_code(404);
        let (level, _, attrs) = response_record("id", &request(), 404, Some(&err), Vec::new());
        assert_eq!(level, Level::Warn);
        assert!(attrs.iter().all(|attr| attr.key != "stack"));
    }
}
