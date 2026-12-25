mod common;

use std::sync::Arc;

use bytes::Bytes;
use common::{client, env};
use http::header::{CONTENT_LENGTH, RANGE};
use http::{HeaderMap, Request, Response};
use imgproxy_storage::{Context, ObjectReader, Reader};
use imgproxy_storage_s3::{Config, Storage};
use imgproxy_storage_testsuite::{
    Object, ReaderSuite, Server, header, read_all, reader_tests, response, send_direct, test_data,
};

const CONTAINER: &str = "test-container";
const KEY: &str = "test-object.txt";

fn error(status: u16, code: &str, message: &str) -> Response<Bytes> {
    let mut res = response(
        status,
        format!(
            "<?xml version=\"1.0\"?>\
             <Error><Code>{code}</Code><Message>{message}</Message></Error>"
        ),
    );
    let headers = res.headers_mut();
    headers.insert("x-amz-request-id", "REQ".parse().unwrap());
    headers.insert("x-amz-id-2", "HOST".parse().unwrap());
    res
}

fn authorization<B>(req: &Request<B>) -> &str {
    req.headers()["authorization"].to_str().unwrap()
}

/// Path-style buckets `test-container` and `denied` with one object.
fn fake_s3(req: &Request<Bytes>) -> Response<Bytes> {
    let path = req.uri().path().trim_start_matches('/');
    match path.split_once('/') {
        Some((CONTAINER | "denied", KEY)) => Object::new(test_data()).serve(req.headers()),
        Some((CONTAINER | "denied", _)) => {
            error(404, "NoSuchKey", "The specified key does not exist.")
        }
        _ => error(404, "NoSuchBucket", "The specified bucket does not exist"),
    }
}

async fn storage(server: &Server, change: impl FnOnce(&mut Config)) -> Storage {
    let mut config = Config::default();
    config.endpoint = server.url().to_owned();
    config.region = "us-east-1".to_owned();
    config.access_points = [("test-access-point".to_owned(), CONTAINER.to_owned())].into();
    change(&mut config);

    Storage::new(&config, client(), &env(&[])).await.unwrap()
}

async fn setup_with_server() -> (ReaderSuite, Server) {
    let server = Server::start(fake_s3).await;
    let suite = ReaderSuite {
        storage: Arc::new(storage(&server, |_| {}).await),
        container: CONTAINER.to_owned(),
        object_key: KEY.to_owned(),
        data: test_data(),
        skip_partial_content_checks: false,
    };
    (suite, server)
}

async fn setup() -> ReaderSuite {
    setup_with_server().await.0
}

reader_tests!(setup);

async fn get(storage: &Storage, bucket: &str, key: &str, query: &str) -> ObjectReader {
    storage
        .get_object(&Context::default(), &HeaderMap::new(), bucket, key, query)
        .await
        .unwrap()
}

async fn text(response: ObjectReader) -> String {
    String::from_utf8(read_all(response).await.unwrap()).unwrap()
}

#[tokio::test]
async fn denied_container_bypass() {
    let (suite, server) = setup_with_server().await;

    suite
        .require_denied_container_bypass_blocked(
            &server,
            "denied",
            async |denied| {
                Arc::new(storage(&server, |c| c.denied_buckets = denied).await) as Arc<dyn Reader>
            },
            send_direct,
        )
        .await;
}

#[tokio::test]
async fn dot_segments() {
    let (suite, server) = setup_with_server().await;
    suite.require_dot_segments_not_sent(&server).await;
}

#[tokio::test]
async fn access_point_replaces_the_bucket() {
    let server = Server::start(fake_s3).await;
    let storage = storage(&server, |_| {}).await;

    let response = get(&storage, "test-access-point", KEY, "a b").await;
    assert_eq!(response.status, 200);
    assert_eq!(read_all(response).await.unwrap(), test_data());

    let requests = server.take_requests();
    let uri = requests[0].uri();
    assert_eq!(uri.path(), "/test-container/test-object.txt");
    assert!(uri.query().unwrap().contains("versionId=a%20b"), "{uri}");
    assert!(authorization(&requests[0]).contains("/us-east-1/s3/aws4_request"));
}

/// The texts are the ones of the Go SDK.
#[tokio::test]
async fn error_texts() {
    let (suite, server) = setup_with_server().await;
    let storage = storage(&server, |_| {}).await;

    let prefix = "operation error S3: GetObject, https response error StatusCode:";
    assert_eq!(
        text(get(&storage, CONTAINER, "x", "").await).await,
        format!(
            "{prefix} 404, RequestID: REQ, HostID: HOST, \
             NoSuchKey: The specified key does not exist."
        )
    );
    assert_eq!(
        text(get(&storage, "other", "x", "").await).await,
        format!(
            "{prefix} 404, RequestID: REQ, HostID: HOST, \
             NoSuchBucket: The specified bucket does not exist"
        )
    );

    let etag = Object::new("").etag;
    let response = suite.get(Some((http::header::IF_NONE_MATCH, &etag))).await;
    assert_eq!(
        text(response).await,
        format!("{prefix} 304, RequestID: , HostID: , api error NotModified: Not Modified")
    );
}

#[tokio::test]
async fn retries_and_then_fails() {
    let server = Server::start(|_| response(503, "")).await;
    let storage = storage(&server, |_| {}).await;

    let response = get(&storage, CONTAINER, KEY, "").await;
    assert_eq!(response.status, 503);
    let text = text(response).await;
    assert!(
        text.contains("exceeded maximum number of attempts, 3, https response error"),
        "{text}"
    );
    assert_eq!(server.take_requests().len(), 3);
}

#[tokio::test]
async fn bucket_in_another_region() {
    let server = Server::start(|req| {
        if authorization(req).contains("/eu-west-3/") {
            return fake_s3(req);
        }
        let mut res = error(301, "PermanentRedirect", "wrong region");
        if !req.uri().path().contains("no-region") {
            res.headers_mut()
                .insert("x-amz-bucket-region", "eu-west-3".parse().unwrap());
        }
        res
    })
    .await;
    let storage = storage(&server, |_| {}).await;

    assert_eq!(get(&storage, CONTAINER, KEY, "").await.status, 200);
    assert_eq!(server.take_requests().len(), 2);

    // The client of the bucket is kept.
    assert_eq!(get(&storage, CONTAINER, KEY, "").await.status, 200);
    assert_eq!(server.take_requests().len(), 1);

    let res = storage
        .get_object(&Context::default(), &HeaderMap::new(), "no-region", KEY, "")
        .await;
    assert!(res.err().unwrap().to_string().contains("StatusCode: 301"));
}

#[tokio::test]
async fn sts_endpoint_that_the_profile_disables_is_not_used() {
    let sts = Server::start(|_| response(400, "")).await;
    // Does not let a request leave the machine.
    let proxy = Server::start(|_| response(400, "")).await;
    let dir = tempfile::tempdir().unwrap();
    let mut requests = Vec::new();

    for ignored in ["false", "true"] {
        let path = dir.path().join(ignored);
        let profile = format!("[default]\nignore_configured_endpoint_urls = {ignored}\n");
        std::fs::write(&path, profile).unwrap();

        let mut config = Config::default();
        config.assume_role_arn = "arn:aws:iam::123456789012:role/r".to_owned();
        let env = env(&[
            ("AWS_ENDPOINT_URL_STS", sts.url()),
            ("AWS_CONFIG_FILE", path.to_str().unwrap()),
        ]);
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::https(proxy.url()).unwrap())
            .build()
            .unwrap();
        let storage = Storage::new(&config, client, &env).await.unwrap();

        let res = storage
            .get_object(&Context::default(), &HeaderMap::new(), CONTAINER, KEY, "")
            .await;
        assert!(res.is_err());
        requests.push(sts.take_requests().len());
    }

    assert_eq!(requests, [1, 0]);
}

#[tokio::test]
async fn assumes_the_role_once() {
    let s3 = Server::start(fake_s3).await;
    let sts = Server::start(|_| {
        response(
            200,
            "<AssumeRoleResponse><AssumeRoleResult><Credentials>\
             <AccessKeyId>ASSUMED</AccessKeyId><SecretAccessKey>s</SecretAccessKey>\
             <SessionToken>TOKEN</SessionToken><Expiration>2999-01-01T00:00:00Z</Expiration>\
             </Credentials></AssumeRoleResult></AssumeRoleResponse>",
        )
    })
    .await;

    let mut config = Config::default();
    config.endpoint = s3.url().trim_start_matches("http://").to_owned();
    config.assume_role_arn = "arn:aws:iam::123456789012:role/r".to_owned();
    config.assume_role_external_id = "ext".to_owned();
    let env = env(&[("AWS_ENDPOINT_URL_STS", sts.url())]);
    let storage = Storage::new(&config, client(), &env).await.unwrap();

    for _ in 0..2 {
        assert_eq!(get(&storage, CONTAINER, KEY, "").await.status, 200);
    }

    let sts = sts.take_requests();
    assert_eq!(sts.len(), 1);
    let body = String::from_utf8_lossy(sts[0].body()).into_owned();
    for part in [
        "Action=AssumeRole&",
        "RoleArn=arn%3Aaws%3Aiam%3A%3A123456789012%3Arole%2Fr",
        "RoleSessionName=aws-go-sdk-",
        "ExternalId=ext",
        "DurationSeconds=900",
    ] {
        assert!(body.contains(part), "{part}: {body}");
    }

    for req in s3.take_requests() {
        let auth = authorization(&req);
        assert!(auth.contains("Credential=ASSUMED/"), "{auth}");
        // No region is set anywhere.
        assert!(auth.contains("/us-west-1/s3/"), "{auth}");
        assert_eq!(req.headers()["x-amz-security-token"], "TOKEN");
    }
}

#[tokio::test]
async fn range_wins_over_conditions() {
    let server = Server::start(fake_s3).await;
    let storage = storage(&server, |_| {}).await;

    let mut headers = HeaderMap::new();
    headers.insert(RANGE, "bytes=5-".parse().unwrap());
    headers.insert("if-none-match", Object::new("").etag.parse().unwrap());
    let response = storage
        .get_object(&Context::default(), &headers, CONTAINER, KEY, "")
        .await
        .unwrap();

    assert_eq!(response.status, 206);
    assert_eq!(header(&response, CONTENT_LENGTH), "123");
    assert!(
        !server.take_requests()[0]
            .headers()
            .contains_key("if-none-match")
    );
}

#[test]
fn empty_access_point() {
    let mut config = Config::default();
    config.access_points = [("a".to_owned(), String::new())].into();
    let err = config.validate().unwrap_err().to_string();
    assert!(err.contains("access point \"a\" ARN is empty"), "{err}");
}
