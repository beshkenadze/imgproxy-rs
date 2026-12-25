//! The text that Go gives to an error of the operating system.

use std::io;

/// Go `syscall.Errno.Error()`: "connection refused", where Rust says
/// "Connection refused (os error 61)".
pub fn errno_text(err: &io::Error) -> String {
    let text = err.to_string();
    let text = text.split(" (os error").next().unwrap_or_default();
    text.to_lowercase()
}

/// Go `os.SyscallError`: "bind: permission denied". An error that does not
/// come from the system keeps its text.
pub fn syscall_error(syscall: &str, err: io::Error) -> io::Error {
    if err.raw_os_error().is_none() {
        return err;
    }
    io::Error::new(err.kind(), format!("{syscall}: {}", errno_text(&err)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_errors_read_as_in_go() {
        // ECONNREFUSED
        let code = if cfg!(target_os = "linux") { 111 } else { 61 };
        let refused = io::Error::from_raw_os_error(code);
        assert_eq!(errno_text(&refused), "connection refused");
        assert_eq!(
            syscall_error("connect", refused).to_string(),
            "connect: connection refused"
        );

        let other = io::Error::new(io::ErrorKind::InvalidInput, "invalid port");
        assert_eq!(syscall_error("bind", other).to_string(), "invalid port");
    }
}
