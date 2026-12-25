use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use imgproxy_errorreport_common::testing::{FakeServer, Response};
use serde_json::{Value, json};

use super::*;

/// Fake keys, and no way to the files of the machine.
fn aws_env(server: &FakeServer, vars: &[(&str, &str)]) -> Env {
    let mut env = Env::from_pairs([
        ("AWS_ACCESS_KEY_ID", "fake-id"),
        ("AWS_SECRET_ACCESS_KEY", "fake-secret"),
        ("AWS_CONFIG_FILE", "/nonexistent/config"),
        ("AWS_SHARED_CREDENTIALS_FILE", "/nonexistent/credentials"),
        ("AWS_ENDPOINT_URL", &server.url),
        ("AWS_MAX_ATTEMPTS", "1"),
    ]);
    for (name, value) in vars {
        env.insert(*name, *value);
    }
    env
}

fn aws_answer(status: u16, body: &Value) -> Response {
    Response::new(status, body.to_string()).header("Content-Type", "application/x-amz-json-1.1")
}

#[test]
fn does_nothing_without_a_source() {
    let mut env = Env::from_pairs([("A", "1")]);
    load(&mut env).unwrap();
    assert_eq!(env.get("A"), Some("1"));
}

#[test]
fn aws_secret() {
    for (vars, region, request) in [
        (&[][..], "us-west-1", json!({"SecretId": "id"})),
        (
            &[
                ("IMGPROXY_ENV_AWS_SECRET_VERSION_ID", "v"),
                ("IMGPROXY_ENV_AWS_SECRET_VERSION_STAGE", "s"),
                ("AWS_REGION", "eu-west-1"),
            ],
            "eu-west-1",
            json!({"SecretId": "id", "VersionId": "v"}),
        ),
        (
            &[
                ("IMGPROXY_ENV_AWS_SECRET_VERSION_STAGE", "s"),
                ("AWS_REGION", "eu-west-1"),
                ("IMGPROXY_ENV_AWS_SECRET_REGION", "eu-west-2"),
            ],
            "eu-west-2",
            json!({"SecretId": "id", "VersionStage": "s"}),
        ),
    ] {
        let server = FakeServer::start(|_| {
            aws_answer(
                200,
                &json!({"SecretString": "IMGPROXY_KEY=aa\nIMGPROXY_SALT=bb"}),
            )
        });
        let mut env = aws_env(&server, vars);
        env.insert("IMGPROXY_ENV_AWS_SECRET_ID", "id");
        env.insert("IMGPROXY_KEY", "old");

        load(&mut env).unwrap();

        assert_eq!(env.get("IMGPROXY_KEY"), Some("aa"));
        assert_eq!(env.get("IMGPROXY_SALT"), Some("bb"));

        let received = server.next();
        assert_eq!(
            received.headers["x-amz-target"],
            "secretsmanager.GetSecretValue"
        );
        assert_eq!(received.json(), request);
        let auth = &received.headers["authorization"];
        assert!(
            auth.contains(&format!("/{region}/secretsmanager/")) && auth.contains("fake-id"),
            "{auth}"
        );
    }
}

#[test]
fn aws_secret_errors() {
    let server = FakeServer::start(|_| {
        aws_answer(
            400,
            &json!({"__type": "ResourceNotFoundException", "message": "no such secret"}),
        )
    });
    let mut env = aws_env(&server, &[("IMGPROXY_ENV_AWS_SECRET_ID", "id")]);
    let err = load(&mut env).unwrap_err().to_string();
    assert!(
        err.starts_with("can't retrieve config from AWS Secrets Manager: ")
            && err.contains("no such secret"),
        "{err}"
    );

    let server = FakeServer::start(|_| aws_answer(200, &json!({"SecretString": "not dotenv"})));
    let mut env = aws_env(&server, &[("IMGPROXY_ENV_AWS_SECRET_ID", "id")]);
    let err = load(&mut env).unwrap_err().to_string();
    assert!(
        err.starts_with("can't parse config from AWS Secrets Manager: "),
        "{err}"
    );

    // A binary secret has no string.
    let server = FakeServer::start(|_| aws_answer(200, &json!({"SecretBinary": "YQ=="})));
    let mut env = aws_env(&server, &[("IMGPROXY_ENV_AWS_SECRET_ID", "id")]);
    load(&mut env).unwrap();
}

#[test]
fn aws_ssm_parameters() {
    let parameter = |name: &str, value: &str, data_type: &str| json!({"Name": name, "Value": value, "DataType": data_type});
    let first = json!({
        "Parameters": [
            parameter("/app/prod/IMGPROXY_KEY", "aa", "text"),
            parameter("/app/prod/IMAGE", "ami-1", "aws:ec2:image"),
        ],
        "NextToken": "next",
    });
    let second = json!({"Parameters": [parameter("/app/prod/IMGPROXY/SALT", "bb", "text")]});
    let server = FakeServer::start(move |request| {
        let is_first = request.json().get("NextToken").is_none();
        aws_answer(200, if is_first { &first } else { &second })
    });

    let mut env = aws_env(
        &server,
        &[
            ("IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH", "/app/prod"),
            ("IMGPROXY_ENV_AWS_SSM_PARAMETERS_REGION", "eu-west-3"),
        ],
    );
    load(&mut env).unwrap();

    assert_eq!(env.get("IMGPROXY_KEY"), Some("aa"));
    assert_eq!(env.get("IMGPROXY_SALT"), Some("bb"));
    assert_eq!(env.get("IMAGE"), None);

    let received = server.next();
    assert_eq!(
        received.json(),
        json!({"Path": "/app/prod", "WithDecryption": true})
    );
    assert!(received.headers["authorization"].contains("/eu-west-3/ssm/"));
    assert_eq!(server.next().json()["NextToken"], "next");
}

#[test]
fn aws_endpoint_that_the_profile_disables_is_not_used() {
    let dir = tempfile::tempdir().unwrap();
    for (source, endpoint, host) in [
        (
            "IMGPROXY_ENV_AWS_SECRET_ID",
            "AWS_ENDPOINT_URL_SECRETS_MANAGER",
            "secretsmanager.us-west-1.amazonaws.com:443",
        ),
        (
            "IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH",
            "AWS_ENDPOINT_URL_SSM",
            "ssm.us-west-1.amazonaws.com:443",
        ),
    ] {
        for ignored in [false, true] {
            let path = dir.path().join(ignored.to_string());
            let profile = format!("[default]\nignore_configured_endpoint_urls = {ignored}\n");
            std::fs::write(&path, profile).unwrap();

            let general = FakeServer::start(|_| aws_answer(200, &json!({})));
            let service = FakeServer::start(|_| aws_answer(200, &json!({})));
            // Does not let a request leave the machine.
            let proxy = FakeServer::start(|_| Response::new(400, ""));
            let mut env = aws_env(
                &general,
                &[
                    (source, "/id"),
                    (endpoint, &service.url),
                    ("HTTPS_PROXY", &proxy.url),
                    ("AWS_CONFIG_FILE", path.to_str().unwrap()),
                ],
            );

            assert_eq!(load(&mut env).is_err(), ignored, "{source}");
            // The server records a request after it answers it, so an expected one is waited for.
            let wait = |expected: bool| Duration::from_secs(if expected { 20 } else { 0 });
            assert_eq!(
                service.try_next(wait(!ignored)).is_some(),
                !ignored,
                "{source}"
            );
            let proxied = proxy.try_next(wait(ignored)).map(|request| request.uri);
            assert_eq!(proxied.as_deref(), ignored.then_some(host));
            assert!(general.try_next(Duration::ZERO).is_none(), "{source}");
        }
    }
}

#[test]
fn aws_ssm_rejects_an_invalid_name() {
    let server = FakeServer::start(|_| {
        aws_answer(
            200,
            &json!({"Parameters": [{"Name": "/app", "Value": "v", "DataType": "text"}]}),
        )
    });
    let mut env = aws_env(&server, &[("IMGPROXY_ENV_AWS_SSM_PARAMETERS_PATH", "/app")]);
    let err = load(&mut env).unwrap_err().to_string();
    assert_eq!(
        err,
        "can't set  env variable from AWS SSM: setenv: invalid argument"
    );
}

fn gcp_key() -> String {
    let key = KeyPair::generate(KeySize::Rsa2048).unwrap();
    let der: aws_lc_rs::encoding::Pkcs8V1Der = key.as_der().unwrap();
    json!({
        "type": "service_account",
        "project_id": "p",
        "private_key_id": "fake",
        "private_key": format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            BASE64_STANDARD.encode(der.as_ref())
        ),
        "client_email": "fake@example.com",
        "token_uri": "http://127.0.0.1:1/token",
    })
    .to_string()
}

fn gcp_load(server: &FakeServer, env: &mut Env) -> Result<()> {
    Loader {
        gcp_endpoint: server.url.clone(),
    }
    .load(env)
}

#[test]
fn gcp_secret() {
    let count = AtomicUsize::new(0);
    let server = FakeServer::start(move |_| {
        // The first answer is retried.
        if count.fetch_add(1, Ordering::Relaxed) == 0 {
            return Response::new(503, "");
        }
        let data = BASE64_STANDARD.encode("IMGPROXY_KEY=aa");
        Response::new(200, json!({"payload": {"data": data}}).to_string())
    });

    let mut env = Env::from_pairs([
        ("IMGPROXY_ENV_GCP_SECRET_ID", "s"),
        ("IMGPROXY_ENV_GCP_SECRET_PROJECT_ID", "p"),
        ("IMGPROXY_ENV_GCP_KEY", &gcp_key()),
    ]);
    gcp_load(&server, &mut env).unwrap();
    assert_eq!(env.get("IMGPROXY_KEY"), Some("aa"));

    server.next();
    let received = server.next();
    assert_eq!(received.method, "GET");
    assert_eq!(
        received.uri,
        "/v1/projects/p/secrets/s/versions/latest:access"
    );

    let token = received.headers["authorization"]
        .strip_prefix("Bearer ")
        .unwrap();
    let claims = BASE64_URL_SAFE_NO_PAD
        .decode(token.split('.').nth(1).unwrap())
        .unwrap();
    let claims: Value = serde_json::from_slice(&claims).unwrap();
    assert_eq!(claims["iss"], "fake@example.com");
    assert_eq!(
        claims["scope"],
        "https://www.googleapis.com/auth/cloud-platform"
    );
}

#[test]
fn gcp_default_credentials_come_from_the_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("key.json");
    std::fs::write(&path, gcp_key()).unwrap();
    let server = FakeServer::start(|_| Response::new(200, r#"{"payload":{}}"#));

    let mut env = Env::from_pairs([
        ("IMGPROXY_ENV_GCP_SECRET_ID", "s"),
        ("IMGPROXY_ENV_GCP_SECRET_PROJECT_ID", "p"),
        ("IMGPROXY_ENV_GCP_SECRET_VERSION_ID", "3"),
        ("GOOGLE_APPLICATION_CREDENTIALS", path.to_str().unwrap()),
    ]);
    // A payload without data sets nothing.
    gcp_load(&server, &mut env).unwrap();
    assert_eq!(
        server.next().uri,
        "/v1/projects/p/secrets/s/versions/3:access"
    );
}

#[test]
fn gcp_errors() {
    let key = gcp_key();
    let env = |key: &str| {
        Env::from_pairs([
            ("IMGPROXY_ENV_GCP_SECRET_ID", "s"),
            ("IMGPROXY_ENV_GCP_SECRET_PROJECT_ID", "p"),
            ("IMGPROXY_ENV_GCP_KEY", key),
        ])
    };

    for (status, body, expected) in [
        (200, "{}", "payload is empty"),
        (
            403,
            r#"{"error":{"message":"denied"}}"#,
            "403 Forbidden: denied",
        ),
    ] {
        let server = FakeServer::start(move |_| Response::new(status, body));
        let err = gcp_load(&server, &mut env(&key)).unwrap_err().to_string();
        assert_eq!(
            err,
            format!("can't get Google Cloud Secret Manager secret: {expected}")
        );
    }

    for key in [
        "no json",
        r#"{"type":"authorized_user"}"#,
        r#"{"type":"service_account"}"#,
    ] {
        let err = load(&mut env(key)).unwrap_err().to_string();
        assert!(
            err.starts_with("can't create Google Cloud Secret Manager client: "),
            "{err}"
        );
    }
}
