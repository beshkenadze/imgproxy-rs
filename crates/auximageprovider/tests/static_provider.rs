use std::io::Read;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use imgproxy_auximageprovider::{Provider, StaticConfig, StaticProvider, new_static_provider};
use imgproxy_base::context::Context;
use imgproxy_base::errctx::Result;
use imgproxy_env::Env;
use imgproxy_fetcher::{Config, Fetcher};
use imgproxy_imagedata::Factory;
use imgproxy_meta::Meta;
use imgproxy_options::Options;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const DATA: &[u8] = include_bytes!("../testdata/test1.jpg");
const PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/test1.jpg");
const OTHER_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/test2.jpg");
const INVALID_URL: &str = "http://invalid-url-that-does-not-exist.invalid";

/// Starts a server with the test image and returns its URL.
async fn start_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());

    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(conn.read_u8().await.unwrap());
            }
            let head = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\
                 Content-Type: image/jpeg\r\nX-Custom-Header: test-value\r\n\
                 Cache-Control: max-age=3600\r\n\r\n",
                DATA.len()
            );
            conn.write_all(&[head.as_bytes(), DATA].concat())
                .await
                .unwrap();
        }
    });

    url
}

async fn provider(base64_data: &str, path: &str, url: &str) -> Result<Option<StaticProvider>> {
    let mut config = Config::default();
    config.transport.http.allow_loopback_source_addresses = true;
    let idf = Factory::new(Fetcher::new(config, &Env::default()).await.unwrap(), None);

    let config = StaticConfig {
        base64_data: base64_data.to_owned(),
        path: path.to_owned(),
        url: url.to_owned(),
    };
    new_static_provider(
        &Context::background(),
        &Meta::background(),
        &config,
        "test image",
        &idf,
    )
    .await
}

fn read(provider: &dyn Provider) -> Vec<u8> {
    let (data, _) = provider.get(&Options::new()).unwrap();
    let mut out = Vec::new();
    data.reader().read_to_end(&mut out).unwrap();
    out
}

#[tokio::test]
async fn new_provider() {
    let encoded = STANDARD.encode(DATA);
    let url = start_server().await;

    for (name, base64_data, path, url) in [
        ("B64", encoded.as_str(), "", ""),
        ("Path", "", PATH, ""),
        ("URL", "", "", url.as_str()),
        ("Base64PreferenceOverPath", &encoded, OTHER_PATH, ""),
        ("PathPreferenceOverURL", "", PATH, INVALID_URL),
    ] {
        let provider = provider(base64_data, path, url).await.unwrap().unwrap();
        assert_eq!(read(&provider), DATA, "{name}");
        // The provider keeps its image.
        assert_eq!(read(&provider), DATA, "{name}");
    }
}

#[tokio::test]
async fn empty_config() {
    assert!(provider("", "", "").await.unwrap().is_none());
}

#[tokio::test]
async fn invalid_sources() {
    let err = provider("", "", INVALID_URL).await.unwrap_err();
    assert!(
        err.to_string().starts_with("can't download test image: "),
        "{err}"
    );

    let err = provider("invalid-base64-data!!!", "", "")
        .await
        .unwrap_err();
    assert_eq!(err.to_string(), "illegal base64 data at input byte 7");
}

#[tokio::test]
async fn headers_passed_through() {
    let provider = provider("", "", &start_server().await)
        .await
        .unwrap()
        .unwrap();
    let (_, headers) = provider.get(&Options::new()).unwrap();

    assert_eq!(headers["x-custom-header"], "test-value");
    assert_eq!(headers["cache-control"], "max-age=3600");
    assert_eq!(headers["content-type"], "image/jpeg");
}

#[test]
fn config_from_env() {
    let env = Env::from_pairs([
        ("IMGPROXY_WATERMARK_DATA", "data"),
        ("IMGPROXY_WATERMARK_PATH", PATH),
        ("IMGPROXY_WATERMARK_URL", "http://a"),
        ("IMGPROXY_FALLBACK_IMAGE_PATH", "/missing/a.jpg"),
        ("IMGPROXY_FALLBACK_IMAGE_URL", "http://b"),
    ]);

    assert_eq!(
        StaticConfig::load_watermark_from_env(&env),
        StaticConfig {
            base64_data: "data".to_owned(),
            path: PATH.to_owned(),
            url: "http://a".to_owned(),
        }
    );
    // Go ignores the error of the missing file.
    assert_eq!(
        StaticConfig::load_fallback_from_env(&env),
        StaticConfig {
            url: "http://b".to_owned(),
            ..Default::default()
        }
    );
}
