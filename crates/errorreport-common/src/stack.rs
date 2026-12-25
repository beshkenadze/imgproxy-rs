use std::backtrace::Backtrace;

use imgproxy_base::errctx::Error;

/// Go keeps this many frames of an error.
const MAX_FRAMES: usize = 10;

/// gobrake keeps this many frames of the reporting call.
const MAX_OWN_FRAMES: usize = 32;

/// The frames that capture the stack of an error, at the top of it.
const CAPTURE: [&str; 7] = [
    "std::backtrace",
    "std::backtrace_rs",
    "imgproxy_base::errctx",
    "core::convert",
    "core::ops::function",
    "core::result",
    "core::option",
];

/// One call of a stack, resolved from the text of a Rust backtrace: the
/// standard library has no stable API for the frames.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The whole path of the function.
    pub function: String,
    /// Empty without debug information.
    pub file: String,
    pub line: u32,
}

impl Frame {
    /// The path that contains the function, and its name. A closure belongs to
    /// the function around it.
    pub fn split_function(&self) -> (&str, &str) {
        let mut path = self.function.as_str();
        while let Some(outer) = path.strip_suffix("::{{closure}}") {
            path = outer;
        }

        let mut depth = 0_usize;
        for (i, c) in path.char_indices().rev() {
            match c {
                // The arrow of a function type is not a bracket.
                '>' if !path[..i].ends_with('-') => depth += 1,
                '<' => depth = depth.saturating_sub(1),
                ':' if depth == 0 && path[..i].ends_with(':') => {
                    return (&path[..i - 1], &self.function[i + 1..]);
                }
                _ => {}
            }
        }
        ("", &self.function)
    }

    /// Whether the function is a part of the Rust runtime or its standard
    /// library.
    pub fn is_std(&self) -> bool {
        self.file.starts_with("/rustc/") || is_in(&self.function, &["std", "core", "alloc"])
    }
}

/// Whether the function, or the type that implements it, is inside a module.
fn is_in(function: &str, modules: &[&str]) -> bool {
    let function = function.trim_start_matches(['<', '&']);
    modules.iter().any(|module| {
        function
            .strip_prefix(module)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with("::"))
    })
}

/// The stack of the error, the innermost call first.
pub fn frames(err: &Error) -> Vec<Frame> {
    parse(&err.format_stack())
        .into_iter()
        .skip_while(|frame| is_in(&frame.function, &CAPTURE))
        .take(MAX_FRAMES)
        .collect()
}

/// The stack of a reporting call without the reporters themselves, the
/// innermost call first.
pub fn own_frames(backtrace: &Backtrace) -> Vec<Frame> {
    parse(&backtrace.to_string())
        .into_iter()
        .skip_while(|frame| {
            is_in(&frame.function, &CAPTURE)
                || frame
                    .function
                    .trim_start_matches(['<', '&'])
                    .starts_with("imgproxy_errorreport")
        })
        .take(MAX_OWN_FRAMES)
        .collect()
}

/// Parses pairs of lines, the second one optional:
///
/// ```text
///    3: module::function
///              at ./src/file.rs:12:5
/// ```
fn parse(text: &str) -> Vec<Frame> {
    let mut frames = Vec::<Frame>::new();

    for line in text.lines().map(str::trim) {
        if let Some(location) = line.strip_prefix("at ") {
            if let Some(frame) = frames.last_mut() {
                (frame.file, frame.line) = parse_location(location);
            }
        } else if let Some((index, function)) = line.split_once(": ")
            && index.parse::<u32>().is_ok()
        {
            frames.push(Frame {
                function: function.to_owned(),
                file: String::new(),
                line: 0,
            });
        }
    }
    frames
}

/// `file:line:column`, the column may be missing.
fn parse_location(location: &str) -> (String, u32) {
    let split = |s: &str| {
        let (head, number) = s.rsplit_once(':')?;
        Some((head.to_owned(), number.parse::<u32>().ok()?))
    };

    match split(location) {
        Some((head, last)) => split(&head).unwrap_or((head, last)),
        None => (location.to_owned(), 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "   0: std::backtrace::Backtrace::create
             at /rustc/01f6/library/std/src/backtrace.rs:331:13
   1: imgproxy_base::errctx::Error::new
             at ./crates/base/src/errctx.rs:112:33
   2: <imgproxy_base::errctx::Error as core::convert::From<E>>::from
   3: imgproxy_fetcher::fetch::{{closure}}
             at ./crates/fetcher/src/lib.rs:20:9
   4: <alloc::boxed::Box<F> as core::ops::function::FnOnce<A>>::call_once
             at /rustc/01f6/library/alloc/src/boxed.rs:1
   5: _main";

    fn frame(function: &str) -> Frame {
        Frame {
            function: function.to_owned(),
            file: String::new(),
            line: 0,
        }
    }

    #[test]
    fn parses_a_backtrace() {
        let frames = parse(TEXT);
        assert_eq!(frames.len(), 6);
        assert_eq!(
            frames[3],
            Frame {
                function: "imgproxy_fetcher::fetch::{{closure}}".to_owned(),
                file: "./crates/fetcher/src/lib.rs".to_owned(),
                line: 20,
            }
        );
        assert_eq!(
            (frames[4].file.as_str(), frames[4].line),
            ("/rustc/01f6/library/alloc/src/boxed.rs", 1)
        );
        assert_eq!(frames[5], frame("_main"));

        assert!(is_in(&frames[2].function, &CAPTURE));
        assert!(frames[4].is_std());
        assert!(!frames[3].is_std());
        assert!(!frame("std_other::f").is_std());
    }

    #[test]
    fn splits_a_function() {
        for (function, module, name) in [
            ("a::b::f", "a::b", "f"),
            (
                "a::S<b::T>::f::{{closure}}::{{closure}}",
                "a::S<b::T>",
                "f::{{closure}}::{{closure}}",
            ),
            (
                "<a::S as b::T<fn(c::X) -> c::Y>>::f",
                "<a::S as b::T<fn(c::X) -> c::Y>>",
                "f",
            ),
            ("main", "", "main"),
        ] {
            assert_eq!(
                frame(function).split_function(),
                (module, name),
                "{function}"
            );
        }
    }

    #[test]
    fn the_stack_of_an_error_starts_where_it_was_made() {
        let frames = frames(&Error::text("boom"));
        assert!(frames.len() <= MAX_FRAMES);
        assert!(
            frames[0]
                .function
                .contains("the_stack_of_an_error_starts_where_it_was_made"),
            "{frames:?}"
        );
        assert!(frames[0].file.ends_with("stack.rs"), "{frames:?}");
        assert!(frames[0].line > 0);
    }
}
