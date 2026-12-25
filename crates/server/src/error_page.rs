//! Port of `server/error_page.go`. `error_page.html` is the Go template with
//! the loops moved here.

use std::borrow::Cow;
use std::error::Error as StdError;
use std::fmt::Write;

use imgproxy_base::{VERSION, errctx};
use imgproxy_httpheaders as httpheaders;

use crate::Request;
use crate::context::cause;
use crate::logging::captured_stack;

const PAGE: &str = include_str!("error_page.html");
const COMMIT: Option<&str> = option_env!("IMGPROXY_GIT_COMMIT");

struct ErrorChainItem {
    type_name: String,
    message: String,
    stack_trace: Vec<StackFrame>,
    docs_url: String,
}

struct StackFrame {
    function: String,
    /// The file and the line, unknown for code without debug info.
    location: Option<(String, String)>,
}

/// Returns the body and its content type: a page if the client accepts HTML,
/// plain text otherwise.
pub(crate) fn generate(err: &errctx::Error, req_id: &str, req: &Request) -> (String, &'static str) {
    if req.header(httpheaders::ACCEPT).contains("text/html") {
        (generate_html(err, req_id), "text/html; charset=utf-8")
    } else {
        let stack = captured_stack(err).unwrap_or_default();
        (format!("{err}\n\n{stack}"), "text/plain; charset=utf-8")
    }
}

fn generate_html(err: &errctx::Error, req_id: &str) -> String {
    let (first, rest) = unwrap_error_chain(err);

    let mut chain = String::new();
    for item in std::iter::once(&first).chain(&rest) {
        write_item(&mut chain, item);
    }

    render(PAGE, |key| match key {
        ".StatusCode" => err.status_code().to_string().into(),
        ".RequestID" => escape(req_id).into(),
        ".PublicMessage" => escape(err.public_message()).into(),
        ".Version" => VERSION.into(),
        ".Commit" => escape(COMMIT.unwrap_or_default()).into(),
        ".Type" => escape(&first.type_name).into(),
        ".Message" => escape(&first.message).into(),
        ".DocsURL" => escape(&first.docs_url).into(),
        ".ErrorChain" => chain.as_str().into(),
        _ => unreachable!("unknown key {key} in the error page"),
    })
}

/// Replaces every `{{key}}`, without looking into the inserted values.
fn render<'a>(template: &str, value: impl Fn(&str) -> Cow<'a, str>) -> String {
    let mut out = String::with_capacity(template.len() * 2);
    let mut rest = template;

    while let Some((text, tail)) = rest.split_once("{{") {
        let (key, tail) = tail.split_once("}}").expect("a closed placeholder");
        out.push_str(text);
        out.push_str(&value(key));
        rest = tail;
    }

    out.push_str(rest);
    out
}

fn write_item(out: &mut String, item: &ErrorChainItem) {
    let _ = write!(
        out,
        r#"
        <div class="error">
            <h2 class="error-type">{}</h2>
            <div class="error-message">{}</div>
"#,
        escape(&item.type_name),
        escape(&item.message),
    );

    if !item.docs_url.is_empty() {
        let url = escape(&item.docs_url);
        let _ = write!(
            out,
            r#"
            <div class="docs-url">
                Documentation: <a href="{url}" target="_blank">{url}</a>
            </div>
"#,
        );
    }

    if !item.stack_trace.is_empty() {
        out.push_str("\n            <div class=\"stack-trace\">\n");
        for frame in &item.stack_trace {
            write_frame(out, frame);
        }
        out.push_str("            </div>\n");
    }

    out.push_str("        </div>\n");
}

fn write_frame(out: &mut String, frame: &StackFrame) {
    let location = frame
        .location
        .as_ref()
        .map_or(String::new(), |(file, line)| {
            format!(
                r#"{}:<span class="stack-frame-line">{}</span>"#,
                escape(file),
                escape(line)
            )
        });

    let _ = write!(
        out,
        r#"
                <div class="stack-frame">
                    <div class="stack-frame-function">{}</div>
                    <div class="stack-frame-location">
                        {location}
                    </div>
                </div>
"#,
        escape(&frame.function),
    );
}

/// The error itself, then its causes.
fn unwrap_error_chain(err: &errctx::Error) -> (ErrorChainItem, Vec<ErrorChainItem>) {
    let first = ErrorChainItem {
        type_name: err.error_type().to_owned(),
        message: err.to_string(),
        stack_trace: captured_stack(err)
            .map(|stack| parse_stack(&stack))
            .unwrap_or_default(),
        docs_url: err.docs_url().to_owned(),
    };

    let causes = std::iter::successors(cause(err.inner()), |&err| cause(err))
        .map(|err| ErrorChainItem {
            type_name: type_name(err),
            message: err.to_string(),
            stack_trace: Vec::new(),
            docs_url: String::new(),
        })
        .collect();

    (first, causes)
}

/// Rust does not know the type behind a `dyn Error`, but a derived `Debug`
/// starts with its name.
fn type_name(err: &dyn StdError) -> String {
    let debug = format!("{err:?}");
    let len = debug
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(debug.len());

    if len == 0 {
        "error".to_owned()
    } else {
        debug[..len].to_owned()
    }
}

/// Reads the text form of a `Backtrace`: its frames are not accessible.
fn parse_stack(stack: &str) -> Vec<StackFrame> {
    let mut frames: Vec<StackFrame> = Vec::new();

    for line in stack.lines().map(str::trim_start) {
        if let Some(location) = line.strip_prefix("at ") {
            // file:line:column
            let mut parts = location.rsplitn(3, ':').skip(1);
            if let (Some(line), Some(file), Some(frame)) =
                (parts.next(), parts.next(), frames.last_mut())
            {
                frame.location = Some((file.to_owned(), line.to_owned()));
            }
        } else if let Some((_, function)) = line.split_once(": ") {
            frames.push(StackFrame {
                function: function.to_owned(),
                location: None,
            });
        }
    }

    frames
}

/// The escaping of Go `html/template`.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '+' => out.push_str("&#43;"),
            '\0' => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::Context;
    use crate::errors::new_request_timeout_error;

    fn request(accept: &str) -> Request {
        let head = http::Request::get("/")
            .header("Accept", accept)
            .body(())
            .unwrap();
        Request::new(head, String::new(), Context::background()).unwrap()
    }

    #[test]
    fn html_page() {
        let err = new_request_timeout_error(Duration::from_millis(1500))
            .with_prefix("<b> {{.RequestID}}")
            .with_docs_url("https://docs.example/#a");
        let (html, content_type) = generate(&err, "req-1", &request("text/html,*/*"));

        assert_eq!(content_type, "text/html; charset=utf-8");
        for part in [
            "<title>Error 503 - imgproxy</title>",
            "<h1 class=\"summary-title\">Timeout</h1>",
            "RequestTimeoutError</h2>",
            "&lt;b&gt; {{.RequestID}}: Request was timed out after 1.5s</div>",
            "<h2 class=\"error-type\">DeadlineExceeded</h2>",
            "<div class=\"error-message\">context deadline exceeded</div>",
            "<a href=\"https://docs.example/#a\" target=\"_blank\">",
            "<span class=\"summary-field-value\">req-1</span>",
            VERSION,
        ] {
            assert!(html.contains(part), "no {part} in {html}");
        }
        assert!(html.trim_end().ends_with("</html>"));
    }

    #[test]
    fn text_page() {
        let (text, content_type) = generate(&errctx::Error::text("boom"), "id", &request("*/*"));

        assert_eq!(content_type, "text/plain; charset=utf-8");
        assert!(text.starts_with("boom\n\n"));
    }

    #[test]
    fn stack_frames() {
        let stack = "   0: <a::B as c::D>::run\n             at /src/a b.rs:12:5\n   1: main\n";
        let frames = parse_stack(stack);

        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].function, "<a::B as c::D>::run");
        assert_eq!(
            frames[0].location,
            Some(("/src/a b.rs".to_owned(), "12".to_owned()))
        );
        assert_eq!(frames[1].function, "main");
        assert!(frames[1].location.is_none());

        let mut out = String::new();
        write_frame(&mut out, &frames[0]);
        assert!(out.contains("/src/a b.rs:<span class=\"stack-frame-line\">12</span>"));
        assert!(out.contains("&lt;a::B as c::D&gt;::run"));
    }
}
