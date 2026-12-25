use std::fs;

use imgproxy_base::errctx::Result;
use imgproxy_env::{self as env, Env};

/// The environment variables of the storage.
#[derive(Clone, Copy, Default)]
pub struct ConfigDesc {
    pub root: env::String,
}

#[derive(Clone, Default)]
pub struct Config {
    /// The directory with the objects. The storage is disabled if it is empty.
    pub root: String,
    desc: ConfigDesc,
}

impl Config {
    pub fn load_from_env(desc: ConfigDesc, env: &Env) -> Result<Self> {
        let mut c = Self {
            desc,
            ..Self::default()
        };
        desc.root.parse(env, &mut c.root)?;

        Ok(c)
    }

    pub fn validate(&self) -> Result<()> {
        if self.root.is_empty() {
            return Ok(());
        }

        let desc = &self.desc.root;
        let stat = fs::metadata(&self.root).map_err(|err| {
            desc.errorf(format_args!(
                "cannot use local directory: stat {}: {err}",
                self.root
            ))
        })?;

        if !stat.is_dir() {
            return Err(desc.errorf("cannot use local directory: not a directory"));
        }

        if self.root == "/" {
            tracing::warn!("Exposing root via IMGPROXY_LOCAL_FILESYSTEM_ROOT is unsafe");
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESC: ConfigDesc = ConfigDesc {
        root: env::string("IMGPROXY_LOCAL_FILESYSTEM_ROOT"),
    };

    fn load(root: &str) -> Config {
        let env = Env::from_pairs([("IMGPROXY_LOCAL_FILESYSTEM_ROOT", root)]);
        Config::load_from_env(DESC, &env).unwrap()
    }

    #[test]
    fn validates_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, "").unwrap();

        load("").validate().unwrap();
        load(dir.path().to_str().unwrap()).validate().unwrap();

        for (path, expected) in [
            (file, "not a directory"),
            (
                dir.path().join("missing"),
                "cannot use local directory: stat ",
            ),
        ] {
            let err = load(path.to_str().unwrap()).validate().unwrap_err();
            let err = err.to_string();
            assert!(err.contains(expected), "{err}");
            assert!(err.contains("IMGPROXY_LOCAL_FILESYSTEM_ROOT"), "{err}");
        }
    }
}
