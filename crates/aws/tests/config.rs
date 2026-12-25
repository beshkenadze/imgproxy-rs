//! The tests give both shared files, so nothing is read from the machine.

use std::sync::{Arc, Mutex};

use aws_config::retry::RetryMode;
use aws_credential_types::provider::ProvideCredentials;
use aws_types::service_config::ServiceConfigKey;
use imgproxy_env::Env;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const CALLER_IDENTITY: &str = "<GetCallerIdentityResponse><GetCallerIdentityResult>\
    <Account>123</Account></GetCallerIdentityResult></GetCallerIdentityResponse>";

fn env(pairs: &[(&str, &str)]) -> Env {
    let mut env = Env::from_pairs([
        ("AWS_CONFIG_FILE", "/nonexistent/config"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent/credentials"),
    ]);
    for (name, value) in pairs {
        env.insert(*name, *value);
    }
    env
}

fn temp_file(contents: &str) -> tempfile::NamedTempFile {
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(file.path(), contents).unwrap();
    file
}

/// Answers every request with `status` and `body` and records its head.
async fn serve(status: u16, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));

    let recorded = requests.clone();
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let mut data = Vec::new();
            let mut buf = [0; 4096];
            while !data.windows(4).any(|w| w == b"\r\n\r\n") {
                match conn.read(&mut buf).await {
                    Ok(n) if n > 0 => data.extend_from_slice(&buf[..n]),
                    _ => break,
                }
            }
            recorded
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&data).to_lowercase());

            let res = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = conn.write_all(res.as_bytes()).await;
        }
    });

    (url, requests)
}

fn sts(env: &Env, conf: &aws_types::SdkConfig) -> aws_sdk_sts::Client {
    let builder = aws_sdk_sts::config::Builder::from(conf)
        .endpoint_url(imgproxy_aws::service_endpoint(env, "STS").unwrap());
    aws_sdk_sts::Client::from_conf(builder.build())
}

#[tokio::test]
async fn sends_signed_requests_through_both_clients() {
    let (url, requests) = serve(200, CALLER_IDENTITY).await;
    let env = env(&[
        ("AWS_ACCESS_KEY_ID", "TESTKEY"),
        ("AWS_SECRET_ACCESS_KEY", "secret"),
        ("AWS_SESSION_TOKEN", "sessiontoken"),
        ("AWS_REGION", "eu-west-3"),
        ("AWS_ENDPOINT_URL_STS", &url),
    ]);

    let default = imgproxy_aws::load_config(&env).await.unwrap();
    let client = reqwest::Client::builder()
        .no_proxy()
        .default_headers(
            [(http::header::VIA, http::HeaderValue::from_static("own"))]
                .into_iter()
                .collect(),
        )
        .build()
        .unwrap();
    let own = imgproxy_aws::with_client(&default, client);

    for conf in [&default, &own] {
        let res = sts(&env, conf).get_caller_identity().send().await.unwrap();
        assert_eq!(res.account(), Some("123"));
    }

    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        assert!(request.contains("credential=testkey/"), "{request}");
        assert!(request.contains("/eu-west-3/sts/"), "{request}");
        assert!(request.contains("x-amz-security-token: sessiontoken"));
    }
    assert!(!requests[0].contains("via: own"));
    assert!(requests[1].contains("via: own"));
}

#[tokio::test]
async fn errors_expose_the_response_and_retries_follow_the_env() {
    let (url, requests) = serve(503, "").await;
    let env = env(&[
        ("AWS_ACCESS_KEY_ID", "k"),
        ("AWS_SECRET_ACCESS_KEY", "s"),
        ("AWS_REGION", "r"),
        ("AWS_MAX_ATTEMPTS", "2"),
        ("AWS_ENDPOINT_URL", &url),
    ]);

    let conf = imgproxy_aws::load_config(&env).await.unwrap();
    let err = sts(&env, &conf)
        .get_caller_identity()
        .send()
        .await
        .unwrap_err();

    assert_eq!(err.raw_response().unwrap().status().as_u16(), 503);
    assert_eq!(requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn profile_is_used_after_the_env() {
    let file = temp_file(
        "[default]\nregion = from-default\n\
         [profile p]\nregion = from-profile\nmax_attempts = 7\n\
         aws_access_key_id = PROFILE\naws_secret_access_key = s\n",
    );
    let path = file.path().to_str().unwrap();

    let conf = imgproxy_aws::load_config(&env(&[
        ("AWS_CONFIG_FILE", path),
        ("AWS_DEFAULT_PROFILE", "p"),
        ("AWS_RETRY_MODE", "adaptive"),
    ]))
    .await
    .unwrap();

    assert_eq!(conf.region().unwrap().as_ref(), "from-profile");
    let retries = conf.retry_config().unwrap();
    assert_eq!(
        (retries.max_attempts(), retries.mode()),
        (7, RetryMode::Adaptive)
    );
    let credentials = conf.credentials_provider().unwrap();
    let credentials = credentials.provide_credentials().await.unwrap();
    assert_eq!(credentials.access_key_id(), "PROFILE");

    let conf = imgproxy_aws::load_config(&env(&[
        ("AWS_CONFIG_FILE", path),
        ("AWS_DEFAULT_REGION", "from-env"),
    ]))
    .await
    .unwrap();
    assert_eq!(conf.region().unwrap().as_ref(), "from-env");

    let err = imgproxy_aws::load_config(&env(&[("AWS_CONFIG_FILE", path), ("AWS_PROFILE", "x")]))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("shared config profile, x"));
}

/// Go looks for the web identity before the profile. The request goes to a
/// proxy, because the endpoint of this provider cannot be set.
#[tokio::test]
async fn web_identity_wins_over_the_profile() {
    let (url, requests) = serve(200, "").await;
    let token = temp_file("thetoken");
    let file = temp_file("[default]\naws_access_key_id = P\naws_secret_access_key = s\n");

    let conf = imgproxy_aws::load_config(&env(&[
        ("AWS_CONFIG_FILE", file.path().to_str().unwrap()),
        ("AWS_REGION", "us-east-1"),
        (
            "AWS_WEB_IDENTITY_TOKEN_FILE",
            token.path().to_str().unwrap(),
        ),
        ("AWS_ROLE_ARN", "arn:aws:iam::123:role/r"),
        ("HTTPS_PROXY", &url),
    ]))
    .await
    .unwrap();

    // The fake is not a real proxy, so the request itself fails.
    let credentials = conf.credentials_provider().unwrap();
    assert!(credentials.provide_credentials().await.is_err());
    assert!(requests.lock().unwrap()[0].starts_with("connect sts."));
}

#[tokio::test]
async fn no_region_is_not_an_error() {
    let conf = imgproxy_aws::load_config(&env(&[])).await.unwrap();
    assert!(conf.region().is_none());
}

#[tokio::test]
async fn invalid_values_are_errors() {
    for (name, value) in [
        ("AWS_MAX_ATTEMPTS", "many"),
        ("AWS_RETRY_MODE", "never"),
        ("AWS_USE_FIPS_ENDPOINT", "1"),
        ("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "invalid"),
        ("AWS_RESPONSE_CHECKSUM_VALIDATION", "x"),
        ("AWS_CA_BUNDLE", "/nonexistent/ca.pem"),
    ] {
        assert!(
            imgproxy_aws::load_config(&env(&[(name, value)]))
                .await
                .is_err(),
            "{name}"
        );
    }
}

#[test]
fn endpoints() {
    let get = |pairs: &[(&str, &str)]| imgproxy_aws::service_endpoint(&env(pairs), "S3");

    assert_eq!(get(&[]), None);
    assert_eq!(get(&[("AWS_ENDPOINT_URL", "a")]).unwrap(), "a");
    let both = [("AWS_ENDPOINT_URL", "a"), ("AWS_ENDPOINT_URL_S3", "b")];
    assert_eq!(get(&both).unwrap(), "b");
    let ignored = [
        ("AWS_ENDPOINT_URL", "a"),
        ("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "true"),
    ];
    assert_eq!(get(&ignored), None);
}

/// What a client of STS takes from the config: its own endpoint or the common one.
async fn config_endpoints(env: &Env) -> (Option<String>, Option<String>) {
    let conf = imgproxy_aws::load_config(env).await.unwrap();
    let key = ServiceConfigKey::builder()
        .service_id("STS")
        .env("AWS_ENDPOINT_URL")
        .profile("endpoint_url")
        .build()
        .unwrap();

    (
        conf.service_config().unwrap().load_config(key),
        conf.endpoint_url().map(str::to_owned),
    )
}

/// Starts the test again with the variables in the environment of the process.
/// Returns false in that second process.
async fn run_in_process(name: &'static str, vars: Vec<(&'static str, String)>) -> bool {
    const MARK: &str = "IMGPROXY_AWS_TEST_CHILD";

    if std::env::var_os(MARK).is_some() {
        return false;
    }

    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .env(MARK, "1")
            .envs(vars)
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
    true
}

/// The variables of the process must not matter.
#[tokio::test]
async fn endpoints_of_the_process_are_not_used() {
    let process = "http://127.0.0.1:1".to_owned();
    let vars = vec![
        ("AWS_ENDPOINT_URL", process.clone()),
        ("AWS_ENDPOINT_URL_STS", process),
    ];
    if run_in_process("endpoints_of_the_process_are_not_used", vars).await {
        return;
    }

    assert_eq!(config_endpoints(&env(&[])).await, (None, None));
    let ignored = env(&[
        ("AWS_ENDPOINT_URL", "http://a"),
        ("AWS_ENDPOINT_URL_STS", "http://b"),
        ("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "TRUE"),
    ]);
    assert_eq!(config_endpoints(&ignored).await, (None, None));

    let (url, requests) = serve(200, CALLER_IDENTITY).await;
    let env = env(&[
        ("AWS_ACCESS_KEY_ID", "TESTKEY"),
        ("AWS_SECRET_ACCESS_KEY", "secret"),
        ("AWS_REGION", "eu-west-1"),
        ("AWS_ENDPOINT_URL", "http://127.0.0.1:2"),
        ("AWS_ENDPOINT_URL_STS", &url),
    ]);
    let conf = imgproxy_aws::load_config(&env).await.unwrap();
    let sts = aws_sdk_sts::Client::new(&conf);
    sts.get_caller_identity().send().await.unwrap();
    assert_eq!(requests.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn endpoints_of_the_profile() {
    let config = |ignore| {
        temp_file(&format!(
            "[default]\nservices = s\nendpoint_url = http://common\n\
             ignore_configured_endpoint_urls = {ignore}\n\
             [services s]\nsts =\n  endpoint_url = http://sts\n"
        ))
    };
    let some = |url: &str| Some(url.to_owned());

    let file = config("false");
    let path = file.path().to_str().unwrap();
    assert_eq!(
        config_endpoints(&env(&[("AWS_CONFIG_FILE", path)])).await,
        (some("http://sts"), some("http://common"))
    );
    // Go prefers the variable also to the endpoint of the service.
    let from_env = env(&[
        ("AWS_CONFIG_FILE", path),
        ("AWS_ENDPOINT_URL", "http://env"),
    ]);
    assert_eq!(
        config_endpoints(&from_env).await,
        (some("http://env"), some("http://env"))
    );

    let file = config("true");
    let path = file.path().to_str().unwrap();
    assert_eq!(
        config_endpoints(&env(&[("AWS_CONFIG_FILE", path)])).await,
        (None, None)
    );
    // The variable wins over the profile.
    let not_ignored = env(&[
        ("AWS_CONFIG_FILE", path),
        ("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "false"),
    ]);
    assert_eq!(
        config_endpoints(&not_ignored).await,
        (some("http://sts"), some("http://common"))
    );
}

/// The SDK takes the address of the metadata service from the process.
#[tokio::test]
async fn region_is_not_requested_from_the_metadata_service() {
    let (url, requests) = serve(404, "").await;
    let vars = vec![("AWS_EC2_METADATA_SERVICE_ENDPOINT", url)];
    if run_in_process("region_is_not_requested_from_the_metadata_service", vars).await {
        let requests = requests.lock().unwrap();
        assert!(requests[0].starts_with("get /loaded"), "{requests:?}");
        // Go also looks there for credentials, when they are needed.
        assert!(requests.len() > 1, "the service was not reached");
        return;
    }

    let config = temp_file("[default]\noutput = json\n[profile p]\noutput = json\n");
    let config = config.path().to_str().unwrap();
    let token = temp_file("token");
    let token = token.path().to_str().unwrap();
    let mut credentials = None;
    for vars in [
        &[][..],
        &[("AWS_CONFIG_FILE", config), ("AWS_PROFILE", "p")],
        &[("AWS_ACCESS_KEY_ID", "k"), ("AWS_SECRET_ACCESS_KEY", "s")],
        &[
            ("AWS_WEB_IDENTITY_TOKEN_FILE", token),
            ("AWS_ROLE_ARN", "arn:aws:iam::123456789012:role/r"),
        ],
    ] {
        let conf = imgproxy_aws::load_config(&env(vars)).await.unwrap();
        assert!(conf.region().is_none());
        credentials = credentials.or(conf.credentials_provider());
    }

    let service = std::env::var("AWS_EC2_METADATA_SERVICE_ENDPOINT").unwrap();
    reqwest::get(format!("{service}/loaded")).await.unwrap();

    // The first case has no credentials at all.
    let res = credentials.unwrap().provide_credentials().await;
    assert!(res.is_err());
}

/// The chain of a config without a region is not the one of the SDK.
#[tokio::test]
async fn profile_credentials_without_a_region() {
    let file = temp_file(
        "[default]\naws_access_key_id = D\naws_secret_access_key = s\n[p]\naws_access_key_id = P\naws_secret_access_key = s\n",
    );
    let file = file.path().to_str().unwrap();

    for (profile, key) in [("", "D"), ("p", "P")] {
        let env = env(&[
            ("AWS_SHARED_CREDENTIALS_FILE", file),
            ("AWS_PROFILE", profile),
        ]);
        let conf = imgproxy_aws::load_config(&env).await.unwrap();
        let provider = conf.credentials_provider().unwrap();
        let credentials = provider.provide_credentials().await.unwrap();
        assert_eq!(credentials.access_key_id(), key);
    }
}

#[tokio::test]
async fn ca_bundle_of_the_profile() {
    let load = async |vars: &[(&str, &str)], bundle: &str| {
        let config = temp_file(&format!("[default]\nca_bundle = {bundle}\n"));
        let mut env = env(vars);
        env.insert("AWS_CONFIG_FILE", config.path().to_str().unwrap());
        let res = imgproxy_aws::load_config(&env).await;
        res.err().map(|err| err.to_string())
    };

    let missing = Some("open /nonexistent/ca.pem: no such file or directory".to_owned());
    assert_eq!(load(&[], "/nonexistent/ca.pem").await, missing);

    let empty = temp_file("not a certificate");
    let empty = empty.path().to_str().unwrap();
    let error = Some("failed to load custom CA bundle PEM file".to_owned());
    assert_eq!(load(&[], empty).await, error);

    // The variable wins.
    let vars = [("AWS_CA_BUNDLE", empty)];
    assert_eq!(load(&vars, "/nonexistent/ca.pem").await, error);
}
