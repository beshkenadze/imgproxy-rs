//! Go `contrib/detectors/aws`: the attributes of the EC2 instance, the ECS
//! task and the EKS cluster that imgproxy runs in.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

use imgproxy_env::Env;
use opentelemetry::KeyValue;
use reqwest::{Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;

const CONTAINER_ID_LENGTH: usize = 64;

/// Attributes in the order of the detectors: a later one wins.
pub(crate) async fn detect(env: &Env) -> Vec<KeyValue> {
    let mut attrs = ec2(env).await.unwrap_or_default();
    attrs.extend(ecs(env).await.unwrap_or_default());
    attrs.extend(eks(env).await.unwrap_or_default());
    attrs
}

fn string(key: &'static str, value: impl Into<String>) -> KeyValue {
    KeyValue::new(key, value.into())
}

fn var<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
    env.get(name).filter(|v| !v.is_empty())
}

fn is_true(env: &Env, name: &str) -> bool {
    var(env, name).is_some_and(|v| v.eq_ignore_ascii_case("true"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct InstanceIdentity {
    region: String,
    availability_zone: String,
    account_id: String,
    instance_id: String,
    image_id: String,
    instance_type: String,
}

async fn ec2(env: &Env) -> Option<Vec<KeyValue>> {
    if is_true(env, "AWS_EC2_METADATA_DISABLED") {
        return None;
    }

    let imds = Imds::new(env).await?;
    let doc = imds
        .get("/latest/dynamic/instance-identity/document")
        .await?;
    let doc: InstanceIdentity = serde_json::from_str(&doc).ok()?;

    let mut attrs = vec![
        string("cloud.provider", "aws"),
        string("cloud.platform", "aws_ec2"),
        string("cloud.region", doc.region),
        string("cloud.availability_zone", doc.availability_zone),
        string("cloud.account.id", doc.account_id),
        string("host.id", doc.instance_id),
        string("host.image.id", doc.image_id),
        string("host.type", doc.instance_type),
    ];
    if let Some(name) = imds.get("/latest/meta-data/hostname").await {
        attrs.push(string("host.name", name));
    }
    Some(attrs)
}

/// The instance metadata service with the timeouts of the Go AWS SDK, so that
/// the start is not slow outside of AWS.
struct Imds {
    client: reqwest::Client,
    endpoint: String,
    token: Option<String>,
}

impl Imds {
    const ATTEMPTS: u32 = 3;

    async fn new(env: &Env) -> Option<Self> {
        let endpoint = var(env, "AWS_EC2_METADATA_SERVICE_ENDPOINT").unwrap_or_else(|| {
            let mode = var(env, "AWS_EC2_METADATA_SERVICE_ENDPOINT_MODE").unwrap_or("");
            if mode.eq_ignore_ascii_case("ipv6") {
                "http://[fd00:ec2::254]"
            } else {
                "http://169.254.169.254"
            }
        });

        let mut imds = Self {
            client: reqwest::Client::builder()
                .no_proxy()
                .connect_timeout(Duration::from_millis(250))
                .read_timeout(Duration::from_millis(500))
                .build()
                .ok()?,
            endpoint: endpoint.trim_end_matches('/').to_owned(),
            token: None,
        };

        const TTL: &str = "x-aws-ec2-metadata-token-ttl-seconds";
        let token = imds
            .send(|| {
                imds.client
                    .put(format!("{}/latest/api/token", imds.endpoint))
                    .header(TTL, "21600")
            })
            .await;
        let token = match token {
            // The only status that rules out the first version.
            Some(res) if res.status() == StatusCode::BAD_REQUEST => return None,
            Some(res) if res.status().is_success() => {
                let ttl = res.headers().get(TTL).and_then(|v| v.to_str().ok());
                match ttl.and_then(|ttl| ttl.parse::<i64>().ok()) {
                    Some(_) => res.text().await.ok(),
                    None => None,
                }
            }
            _ => None,
        };
        if token.is_none() && is_true(env, "AWS_EC2_METADATA_V1_DISABLED") {
            return None;
        }
        imds.token = token;
        Some(imds)
    }

    async fn get(&self, path: &str) -> Option<String> {
        let res = self.send(|| {
            let mut req = self.client.get(format!("{}{path}", self.endpoint));
            if let Some(token) = &self.token {
                req = req.header("x-aws-ec2-metadata-token", token);
            }
            req
        });
        let res = res.await.filter(|res| res.status().is_success())?;
        res.text().await.ok()
    }

    /// Retries the errors of the connection and of the server.
    async fn send(&self, req: impl Fn() -> reqwest::RequestBuilder) -> Option<Response> {
        for attempt in 0..Self::ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_millis(100 << attempt)).await;
            }
            match req().send().await {
                Ok(res) if !res.status().is_server_error() => return Some(res),
                _ => {}
            }
        }
        None
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ContainerMetadata {
    #[serde(rename = "ContainerARN", default)]
    container_arn: String,
    #[serde(default)]
    docker_id: String,
    #[serde(default)]
    log_driver: String,
    #[serde(default)]
    log_options: LogOptions,
}

#[derive(Default, Deserialize)]
struct LogOptions {
    #[serde(rename = "awslogs-group", default)]
    group: String,
    #[serde(rename = "awslogs-region", default)]
    region: String,
    #[serde(rename = "awslogs-stream", default)]
    stream: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct TaskMetadata {
    #[serde(default)]
    cluster: String,
    #[serde(rename = "TaskARN", default)]
    task_arn: String,
    #[serde(default)]
    family: String,
    #[serde(default)]
    revision: String,
    #[serde(default)]
    availability_zone: String,
    #[serde(default)]
    launch_type: String,
}

async fn ecs(env: &Env) -> Option<Vec<KeyValue>> {
    let v3 = var(env, "ECS_CONTAINER_METADATA_URI");
    let v4 = var(env, "ECS_CONTAINER_METADATA_URI_V4");
    v3.or(v4)?;

    let mut container_id = fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|cgroup| ecs_container_id(&cgroup));

    let mut attrs = vec![
        string("cloud.provider", "aws"),
        string("cloud.platform", "aws_ecs"),
        string("container.name", hostname(env)?),
    ];

    if let Some(uri) = v4 {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .ok()?;
        let container = json(client.get(uri)).await?;
        let task = json(client.get(format!("{uri}/task"))).await?;
        attrs.extend(ecs_attributes(&container, task)?);
        if container_id.is_none() && !container.docker_id.is_empty() {
            container_id = Some(container.docker_id);
        }
    }

    attrs.extend(container_id.map(|id| string("container.id", id)));
    Some(attrs)
}

/// `None` discards everything about ECS, like an error in Go.
fn ecs_attributes(container: &ContainerMetadata, task: TaskMetadata) -> Option<Vec<KeyValue>> {
    let base_arn = [&task.task_arn, &container.container_arn, &task.cluster]
        .into_iter()
        .find_map(|arn| arn.rsplit_once(':'))
        .map_or("", |(base, _)| base);
    let full_arn = |arn: &str, kind: &str| {
        if base_arn.is_empty() || arn.starts_with("arn:") {
            arn.to_owned()
        } else {
            format!("{base_arn}:{kind}/{arn}")
        }
    };
    let cluster_arn = full_arn(&task.cluster, "cluster");
    let container_arn = full_arn(&container.container_arn, "container");
    let task_arn = full_arn(&task.task_arn, "task");

    let parts: Vec<&str> = task_arn.split(':').collect();
    let [_, _, _, region, account, resource, ..] = parts[..] else {
        return None;
    };

    let mut attrs = vec![
        string("cloud.region", region),
        string("cloud.account.id", account),
    ];
    if !task.availability_zone.is_empty() {
        attrs.push(string("cloud.availability_zone", task.availability_zone));
    }
    if container.log_driver == "awslogs" {
        attrs.extend(ecs_logs_attributes(&container.log_options, &container_arn)?);
    }
    attrs.extend([
        string("cloud.resource_id", container_arn.clone()),
        string("aws.ecs.container.arn", container_arn),
        string("aws.ecs.cluster.arn", cluster_arn),
        string("aws.ecs.launchtype", task.launch_type.to_lowercase()),
        string("aws.ecs.task.arn", task_arn.clone()),
        string("aws.ecs.task.family", task.family),
        string("aws.ecs.task.revision", task.revision),
    ]);
    let task_id = resource.rsplit('/').next().unwrap_or("");
    if !task_id.is_empty() {
        attrs.push(string("aws.ecs.task.id", task_id));
    }
    Some(attrs)
}

fn ecs_logs_attributes(options: &LogOptions, container_arn: &str) -> Option<Vec<KeyValue>> {
    let LogOptions {
        group,
        region,
        stream,
    } = options;
    let parts: Vec<&str> = container_arn.split(':').collect();
    if group.is_empty() || stream.is_empty() || parts.len() < 6 {
        return None;
    }

    let region = if region.is_empty() { parts[3] } else { region };
    let base = format!(
        "arn:{}:logs:{region}:{}:log-group:{group}",
        parts[1], parts[4]
    );
    let list = |key: &'static str, value: String| {
        KeyValue::new(
            key,
            opentelemetry::Value::Array(vec![opentelemetry::StringValue::from(value)].into()),
        )
    };
    Some(vec![
        list("aws.log.group.names", group.clone()),
        list("aws.log.group.arns", format!("{base}:*")),
        list("aws.log.stream.names", stream.clone()),
        list("aws.log.stream.arns", format!("{base}:log-stream:{stream}")),
    ])
}

/// The match of `/ecs/[^/]+/[a-f0-9]{64}$`.
fn ecs_container_id(cgroup: &str) -> Option<String> {
    cgroup.trim().lines().find_map(|line| {
        let (rest, id) = line.rsplit_once('/')?;
        let (rest, task) = rest.rsplit_once('/')?;
        let is_id = id.len() == CONTAINER_ID_LENGTH
            && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        (is_id && !task.is_empty() && rest.ends_with("/ecs")).then(|| id.to_owned())
    })
}

/// Go `os.Hostname` asks the kernel; there is no safe way to do that here.
fn hostname(env: &Env) -> Option<String> {
    ["/proc/sys/kernel/hostname", "/etc/hostname"]
        .iter()
        .find_map(|path| fs::read_to_string(path).ok())
        .map(|name| name.trim().to_owned())
        .or_else(|| var(env, "HOSTNAME").map(str::to_owned))
}

const K8S_TOKEN: &str = "/var/run/secrets/kubernetes.io/serviceaccount/token";
const K8S_CERT: &str = "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt";

#[derive(Deserialize)]
struct ConfigMap {
    data: Option<HashMap<String, String>>,
}

async fn eks(env: &Env) -> Option<Vec<KeyValue>> {
    let host = var(env, "KUBERNETES_SERVICE_HOST")?;
    let port = var(env, "KUBERNETES_SERVICE_PORT")?;
    if !Path::new(K8S_TOKEN).is_file() || !Path::new(K8S_CERT).is_file() {
        return None;
    }

    let token = fs::read_to_string(K8S_TOKEN).ok()?;
    let cert = reqwest::Certificate::from_pem_bundle(&fs::read(K8S_CERT).ok()?).ok()?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .tls_certs_only(cert)
        .build()
        .ok()?;
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let config_map = |namespace: &str, name: &str| {
        json::<ConfigMap>(
            client
                .get(format!(
                    "https://{host}:{port}/api/v1/namespaces/{namespace}/configmaps/{name}"
                ))
                .bearer_auth(token.trim())
                .header("Accept", "application/json"),
        )
    };

    config_map("kube-system", "aws-auth").await?.data?;
    let info = config_map("amazon-cloudwatch", "cluster-info").await?.data;
    let container_id = docker_container_id(&fs::read_to_string("/proc/self/cgroup").ok()?)?;

    let mut attrs = vec![
        string("cloud.provider", "aws"),
        string("cloud.platform", "aws_eks"),
    ];
    if let Some(name) = info.and_then(|mut info| info.remove("cluster.name"))
        && !name.is_empty()
    {
        attrs.push(string("k8s.cluster.name", name));
    }
    attrs.push(string("container.id", container_id));
    Some(attrs)
}

/// The last 64 characters of a line that matches `^.*/docker/(.+)$`.
fn docker_container_id(cgroup: &str) -> Option<String> {
    let line = cgroup
        .trim()
        .lines()
        .find(|line| line.find("/docker/").is_some_and(|i| line.len() > i + 8))?;
    line.get(line.len().checked_sub(CONTAINER_ID_LENGTH)?..)
        .map(str::to_owned)
}

async fn json<T: DeserializeOwned>(req: reqwest::RequestBuilder) -> Option<T> {
    let res = req.send().await.ok()?.error_for_status().ok()?;
    serde_json::from_slice(&res.bytes().await.ok()?).ok()
}
