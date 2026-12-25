//! Port of the Go `handlers` package: what the image handlers share, and the
//! handlers of the service pages.
//!
//! ```
//! use imgproxy_handlers::{health, landing};
//! use imgproxy_server::{Router, route_handler};
//!
//! fn routes(r: &mut Router) {
//!     for path in ["/", ""] {
//!         r.get(
//!             path,
//!             route_handler(|req_id, rw, req| Box::pin(landing::execute(req_id, rw, req))),
//!             &[],
//!         );
//!     }
//!     // And the same for the health check path of the server config, if it is set.
//!     r.get(
//!         "/health",
//!         route_handler(|req_id, rw, req| Box::pin(health::execute(req_id, rw, req))),
//!         &[],
//!     )
//!     .silent();
//! }
//! ```

mod errors;
pub mod health;
pub mod landing;
mod path;
#[cfg(test)]
mod test_util;

pub use errors::{
    ERR_CATEGORY_CONFIG, ERR_CATEGORY_DOWNLOAD, ERR_CATEGORY_IMAGE_DATA_SIZE, ERR_CATEGORY_IO,
    ERR_CATEGORY_PATH_PARSING, ERR_CATEGORY_PROCESSING, ERR_CATEGORY_QUEUE, ERR_CATEGORY_SECURITY,
    ERR_CATEGORY_TIMEOUT, InvalidUrlError, ResponseWriteError, new_cant_load_error,
    new_cant_save_error, new_invalid_path_error, new_response_write_error,
};
pub use path::{redenormalize_path, split_path_signature};
