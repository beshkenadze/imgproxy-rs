//! Proves the suite on the file storage.

use std::sync::{Arc, LazyLock};

use imgproxy_storage_fs::{Config, Storage};
use imgproxy_storage_testsuite::{ReaderSuite, reader_tests, test_data};
use tempfile::TempDir;

const KEY: &str = "test-object.txt";

static DIR: LazyLock<TempDir> = LazyLock::new(|| {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    std::fs::write(dir.path().join(KEY), test_data()).unwrap();
    dir
});

async fn setup() -> ReaderSuite {
    let mut config = Config::default();
    config.root = DIR.path().to_str().unwrap().to_owned();

    ReaderSuite {
        storage: Arc::new(Storage::new(&config).unwrap()),
        container: String::new(),
        object_key: KEY.to_owned(),
        data: test_data(),
        skip_partial_content_checks: false,
    }
}

reader_tests!(setup);
