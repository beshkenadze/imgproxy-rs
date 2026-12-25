//! Port of the Go `env` package: descriptors of the configuration variables.
//!
//! Descriptors never read the process environment. They read an [`Env`], a
//! snapshot that `main` takes once with [`Env::from_process`] and completes
//! with [`load`]; tests build their own with [`Env::from_pairs`].
//!
//! ```
//! use imgproxy_base::errctx::Result;
//! use imgproxy_env::{self as env, Env};
//!
//! static IMGPROXY_WORKERS: env::Int = env::int("IMGPROXY_WORKERS");
//!
//! struct Config {
//!     workers_number: i64,
//! }
//!
//! impl Config {
//!     fn load_from_env(env: &Env) -> Result<Self> {
//!         let mut c = Self { workers_number: 2 };
//!         env::join([IMGPROXY_WORKERS.parse(env, &mut c.workers_number)])?;
//!         Ok(c)
//!     }
//!
//!     fn validate(&self) -> Result<()> {
//!         if self.workers_number <= 0 {
//!             return Err(IMGPROXY_WORKERS.error_zero_or_negative());
//!         }
//!         Ok(())
//!     }
//! }
//!
//! let c = Config::load_from_env(&Env::from_pairs([("IMGPROXY_WORKERS", "8")])).unwrap();
//! assert_eq!(c.workers_number, 8);
//! c.validate().unwrap();
//! ```

mod desc;
mod dotenv;
mod join;
mod load;
mod parsers;
mod snapshot;
mod types;

pub use desc::Desc;
pub use join::{JoinError, join};
pub use load::{IMGPROXY_ENV_LOCAL_FILE_PATH, load, unmarshal_env};
pub use parsers::{UrlReplacement, regexp_from_pattern};
pub use snapshot::Env;
pub use types::*;
