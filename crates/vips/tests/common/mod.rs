use std::io::Cursor;
use std::sync::{Mutex, MutexGuard, PoisonError};

use imgproxy_env::Env;

#[allow(dead_code)]
pub fn empty_env() -> Env {
    Env::from_pairs::<&str, &str>([])
}

/// Go `TestMain`: every test calls it first.
#[allow(dead_code)]
pub fn init() {
    imgproxy_vips::init_for_tests();
}

/// libvips has one error buffer per process. A test that reads an error
/// message, or that calls `cleanup` or `health`, holds this lock.
#[allow(dead_code)]
pub fn init_for_errors() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    init();
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn fixture(name: &str) -> Cursor<Vec<u8>> {
    let path = format!("{}/testdata/{name}", env!("CARGO_MANIFEST_DIR"));
    Cursor::new(std::fs::read(path).unwrap())
}
