use std::error::Error as StdError;
use std::io;

/// Walks `err` and its sources, as Go's `errors.Is` and `errors.As` do.
///
/// `io::Error::source` skips the error that the `io::Error` wraps, so it has
/// to be unwrapped here.
pub fn error_chain<'a>(
    err: &'a (dyn StdError + 'static),
) -> impl Iterator<Item = &'a (dyn StdError + 'static)> {
    let mut next = Some(err);

    std::iter::from_fn(move || {
        let err = next?;
        next = match err.downcast_ref::<io::Error>() {
            Some(io_err) => io_err.get_ref().map(|inner| inner as _),
            None => err.source(),
        };
        Some(err)
    })
}
