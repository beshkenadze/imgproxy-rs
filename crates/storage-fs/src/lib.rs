//! Port of the Go `storage/fs` package: serves objects from a local directory.

mod config;
mod mime;
mod reader;

use std::path::{Component, Path, PathBuf};

use imgproxy_base::errctx::Result;

pub use config::{Config, ConfigDesc};

pub struct Storage {
    root: PathBuf,
}

impl Storage {
    pub fn new(config: &Config) -> Result<Self> {
        config.validate()?;

        Ok(Self {
            root: clean(Path::new(&config.root)),
        })
    }

    /// Go `http.Dir`: the name is cleaned as an absolute path first, so `..`
    /// cannot leave the root. Symbolic links are followed.
    fn full_path(&self, name: &str) -> PathBuf {
        let mut path = PathBuf::new();
        for component in Path::new(name).components() {
            match component {
                Component::Normal(part) => path.push(part),
                Component::ParentDir => {
                    path.pop();
                }
                _ => {}
            }
        }

        self.root.join(path)
    }
}

/// Go `filepath.Clean`: resolves `..` without a look at the symbolic links.
fn clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match (component, out.components().next_back()) {
            (Component::CurDir, _) | (Component::ParentDir, Some(Component::RootDir)) => {}
            (Component::ParentDir, Some(Component::Normal(_))) => {
                out.pop();
            }
            _ => out.push(component),
        }
    }

    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected values are the output of Go's `filepath.Clean`.
    #[test]
    fn root_is_cleaned_like_in_go() {
        for (path, expected) in [
            ("/data/images/link/..", "/data/images"),
            ("/data//images/./", "/data/images"),
            ("/../../data", "/data"),
            ("/data/..", "/"),
            ("a/../../b", "../b"),
            ("../../a/..", "../.."),
            ("./a", "a"),
            ("a/..", "."),
            ("", "."),
        ] {
            assert_eq!(clean(Path::new(path)).as_os_str(), expected, "{path:?}");
        }
    }

    #[test]
    fn names_stay_inside_the_root() {
        let storage = Storage {
            root: "/root".into(),
        };

        for (name, expected) in [
            ("/a/b.png", "/root/a/b.png"),
            ("//a//./b.png", "/root/a/b.png"),
            ("/../../etc/passwd", "/root/etc/passwd"),
            ("/a/../../../etc/passwd", "/root/etc/passwd"),
            ("/a/b/../c", "/root/a/c"),
            ("/..", "/root"),
            ("/..a/...", "/root/..a/..."),
        ] {
            assert_eq!(storage.full_path(name), Path::new(expected), "{name}");
        }
    }
}
