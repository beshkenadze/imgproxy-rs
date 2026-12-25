/// The name of the operating system as Go spells it (`runtime.GOOS`).
pub const GOOS: &str = {
    if cfg!(target_os = "macos") {
        "darwin"
    } else {
        std::env::consts::OS
    }
};

/// The name of the architecture as Go spells it (`runtime.GOARCH`).
pub const GOARCH: &str = {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else if cfg!(target_arch = "x86_64") {
        "amd64"
    } else {
        std::env::consts::ARCH
    }
};

pub fn hostname() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_platform_like_go() {
        if cfg!(target_os = "linux") {
            assert_eq!(GOOS, "linux");
        } else if cfg!(target_os = "macos") {
            assert_eq!(GOOS, "darwin");
        } else {
            panic!("no expected name for this system");
        }

        if cfg!(target_arch = "aarch64") {
            assert_eq!(GOARCH, "arm64");
        } else if cfg!(target_arch = "x86_64") {
            assert_eq!(GOARCH, "amd64");
        } else {
            panic!("no expected name for this architecture");
        }
    }
}
