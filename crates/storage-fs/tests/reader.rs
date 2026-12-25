//! The part of the Go `storage/testsuite` that applies to a storage without
//! containers, plus the tests of `storage/fs`.

use std::fs;
use std::time::Duration;

use http::HeaderMap;
use http::header::{
    CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, HeaderName, HeaderValue, IF_MODIFIED_SINCE,
    IF_NONE_MATCH, LAST_MODIFIED, RANGE,
};
use imgproxy_storage::{Context, ObjectReader, Reader};
use imgproxy_storage_fs::{Config, Storage};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

const KEY: &str = "test-object.txt";

struct Suite {
    dir: TempDir,
    storage: Storage,
    data: Vec<u8>,
}

impl Suite {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..128u8).map(|i| i.wrapping_mul(37) ^ 0xa5).collect();
        fs::write(dir.path().join(KEY), &data).unwrap();

        let mut config = Config::default();
        config.root = dir.path().to_str().unwrap().to_owned();

        Self {
            storage: Storage::new(&config).unwrap(),
            dir,
            data,
        }
    }

    async fn get(&self, key: &str, header: Option<(HeaderName, &str)>) -> ObjectReader {
        let mut headers = HeaderMap::new();
        if let Some((name, value)) = header {
            headers.insert(name, HeaderValue::from_str(value).unwrap());
        }

        self.storage
            .get_object(&Context::default(), &headers, "", key, "")
            .await
            .unwrap()
    }

    async fn check_conditional_header(&self, req: HeaderName, res: HeaderName) {
        let value = self.get(KEY, None).await.headers[res].clone();
        let object = self.get(KEY, Some((req, value.to_str().unwrap()))).await;

        assert_eq!(object.status, 304);
        assert!(object.body.is_none());
    }
}

async fn read(object: ObjectReader) -> Vec<u8> {
    let mut data = Vec::new();
    let mut body = object.body.unwrap();
    body.read_to_end(&mut data).await.unwrap();
    data
}

#[tokio::test]
async fn full_object() {
    let s = Suite::new();
    let object = s.get(KEY, None).await;

    assert_eq!(object.status, 200);
    assert_eq!(object.content_length(), 128);
    assert_eq!(object.headers["Accept-Ranges"], "bytes");
    assert!(!object.headers[ETAG].is_empty());
    assert!(!object.headers[LAST_MODIFIED].is_empty());
    assert_eq!(read(object).await, s.data);
}

#[tokio::test]
async fn large_file_and_range_cross_buffer_boundaries() {
    let s = Suite::new();
    let data: Vec<u8> = (0..=250).cycle().take(600_000).collect();
    fs::write(s.dir.path().join(KEY), &data).unwrap();
    let full = s.get(KEY, None).await;
    assert_eq!(read(full).await, data);

    let range = s.get(KEY, Some((RANGE, "bytes=17-550000"))).await;
    assert_eq!(range.status, 206);
    assert_eq!(range.content_length(), 550_000 - 17 + 1);
    assert_eq!(read(range).await, data[17..=550_000]);
}

#[tokio::test]
async fn if_none_match_returns_304() {
    Suite::new()
        .check_conditional_header(IF_NONE_MATCH, ETAG)
        .await;
}

#[tokio::test]
async fn updated_etag_returns_200() {
    let s = Suite::new();
    let etag = s.get(KEY, None).await.headers[ETAG].clone();
    let wrong = format!("{}_wrong", etag.to_str().unwrap());

    let object = s.get(KEY, Some((IF_NONE_MATCH, &wrong))).await;
    assert_eq!(object.status, 200);
    assert!(object.body.is_some());
}

#[tokio::test]
async fn if_modified_since_returns_304() {
    Suite::new()
        .check_conditional_header(IF_MODIFIED_SINCE, LAST_MODIFIED)
        .await;
}

#[tokio::test]
async fn updated_last_modified_returns_200() {
    let s = Suite::new();
    let last_modified = s.get(KEY, None).await.headers[LAST_MODIFIED].clone();
    let last_modified = httpdate::parse_http_date(last_modified.to_str().unwrap()).unwrap();
    let older = httpdate::fmt_http_date(last_modified - Duration::from_secs(60));

    let object = s.get(KEY, Some((IF_MODIFIED_SINCE, &older))).await;
    assert_eq!(object.status, 200);
    assert!(object.body.is_some());
}

#[tokio::test]
async fn range_requests() {
    let s = Suite::new();

    for (range, content_range, expected) in [
        ("bytes=10-19", "bytes 10-19/128", 10..20),
        ("bytes=0-3", "bytes 0-3/128", 0..4),
        ("bytes=100-", "bytes 100-127/128", 100..128),
    ] {
        let object = s.get(KEY, Some((RANGE, range))).await;

        assert_eq!(object.status, 206, "{range}");
        assert_eq!(object.headers[CONTENT_RANGE], content_range);
        assert_eq!(
            object.headers[CONTENT_LENGTH],
            expected.len().to_string().as_str()
        );
        assert_eq!(read(object).await, s.data[expected], "{range}");
    }

    // The bounds are not checked against the size, as in Go.
    let object = s.get(KEY, Some((RANGE, "bytes=200-"))).await;
    assert_eq!(object.status, 206);
    assert!(read(object).await.is_empty());

    let object = s.get(KEY, Some((RANGE, "bytes=0-0"))).await;
    assert_eq!(object.status, 200);

    let object = s.get(KEY, Some((RANGE, "bytes=-5"))).await;
    assert_eq!(object.status, 416);
}

#[tokio::test]
async fn object_not_found() {
    let s = Suite::new();
    fs::create_dir(s.dir.path().join("subdir")).unwrap();

    for (key, message) in [
        (
            "nonexistent/object.png",
            "/nonexistent/object.png doesn't exist",
        ),
        (
            "test-object.txt/object.png",
            "/test-object.txt/object.png doesn't exist",
        ),
        ("subdir", "/subdir is directory"),
        ("..", "/.. is directory"),
        ("", "invalid FS Storage URL: object name is empty"),
    ] {
        let object = s.get(key, None).await;
        assert_eq!(object.status, 404, "{key}");
        assert_eq!(read(object).await, message.as_bytes());
    }
}

#[tokio::test]
async fn cannot_leave_the_root() {
    let s = Suite::new();
    let root = s.dir.path().join("root");
    fs::create_dir(&root).unwrap();

    let mut config = Config::default();
    config.root = root.to_str().unwrap().to_owned();
    let storage = Storage::new(&config).unwrap();

    let object = storage
        .get_object(
            &Context::default(),
            &HeaderMap::new(),
            "",
            "../test-object.txt",
            "",
        )
        .await
        .unwrap();
    assert_eq!(object.status, 404);
}

/// Go cleans the root as a string: `link/..` is the directory of the link, not
/// the parent of its target.
#[cfg(unix)]
#[tokio::test]
async fn dot_dot_after_a_symlink_in_the_root() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["images", "other", "other/subdir"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("photo.txt"), name).unwrap();
    }
    let images = dir.path().join("images");
    std::os::unix::fs::symlink(dir.path().join("other/subdir"), images.join("link")).unwrap();

    for (root, expected) in [("link/..", "images"), ("link", "other/subdir")] {
        let mut config = Config::default();
        config.root = images.join(root).to_str().unwrap().to_owned();
        let storage = Storage::new(&config).unwrap();

        let object = storage
            .get_object(&Context::default(), &HeaderMap::new(), "", "photo.txt", "")
            .await
            .unwrap();
        assert_eq!(read(object).await, expected.as_bytes(), "{root}");
    }
}

#[tokio::test]
async fn content_type_by_content_then_by_extension() {
    let s = Suite::new();

    for (name, data, expected) in [
        ("png.jpg", &b"\x89PNG\r\n\x1a\n"[..], "image/png"),
        ("image.svg", b"<svg></svg>", "image/svg+xml"),
        ("image.SVG", b"<svg></svg>", "image/svg+xml"),
        ("no-extension", b"text", "text/plain; charset=utf-8"),
        ("empty.png", b"", "image/png"),
    ] {
        fs::write(s.dir.path().join(name), data).unwrap();
        let object = s.get(name, None).await;
        assert_eq!(object.headers[CONTENT_TYPE], expected, "{name}");
        assert_eq!(read(object).await, data, "{name}");
    }

    fs::write(s.dir.path().join("empty"), b"").unwrap();
    assert!(
        !s.get("empty", None)
            .await
            .headers
            .contains_key(CONTENT_TYPE)
    );
}
