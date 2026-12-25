use std::backtrace::Backtrace;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http::StatusCode;
use http::header::{AUTHORIZATION, CONTENT_TYPE, USER_AGENT};
use imgproxy_base::errctx::{Error, Result};
use imgproxy_errorreport_common::Report;
use jiff::Timestamp;
use serde_json::Value;

use crate::Config;
use crate::notice::{NOTIFIER_NAME, NOTIFIER_VERSION, NoticeBuilder};

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_NOTICE_LEN: usize = 64 * 1024;
const BACKLOG_SIZE: usize = 100;
const BACKLOG_PERIOD: Duration = Duration::from_secs(60);

pub(crate) struct Notifier {
    pub(crate) client: reqwest::Client,
    pub(crate) project_id: i64,
    pub(crate) remote_config_host: String,

    project_key: String,
    /// The remote configuration can change it.
    host: Mutex<String>,
    notices: NoticeBuilder,

    /// Unix time.
    rate_limit_reset: AtomicI64,
    /// Notices that Airbrake could not take.
    backlog: Mutex<Vec<String>>,
}

impl Notifier {
    pub(crate) fn new(config: &Config) -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(HTTP_TIMEOUT)
                .build()
                .map_err(Error::new)?,
            project_id: config.project_id,
            remote_config_host: config.remote_config_host.clone(),
            project_key: config.project_key.clone(),
            host: Mutex::new(config.host.clone()),
            notices: NoticeBuilder::new(config),
            rate_limit_reset: AtomicI64::new(0),
            backlog: Mutex::default(),
        })
    }

    pub(crate) fn set_host(&self, host: &str) {
        host.clone_into(&mut self.host.lock().unwrap_or_else(PoisonError::into_inner));
    }

    pub(crate) async fn send(self: &Arc<Self>, report: Report, stack: Backtrace) -> Result<()> {
        let notifier = Arc::clone(self);
        let notice = tokio::task::spawn_blocking(move || {
            notifier.notices.build(&report, &stack).to_string()
        })
        .await
        .map_err(Error::new)?;

        self.send_notice(notice, BACKLOG_PERIOD).await
    }

    async fn send_notice(self: &Arc<Self>, notice: String, backlog_period: Duration) -> Result<()> {
        let now = Timestamp::now().as_second();
        if now < self.rate_limit_reset.load(Ordering::Acquire) {
            return Err(Error::text("gobrake: IP is rate limited"));
        }
        if notice.len() > MAX_NOTICE_LEN {
            return Err(too_big());
        }

        let response = self.post(notice.clone()).await?;
        let status = response.status();
        let delay = response
            .headers()
            .get("X-RateLimit-Delay")
            .and_then(|v| v.to_str().ok()?.parse::<i64>().ok());
        let body = response.bytes().await.map_err(Error::new)?;

        if status.is_success() {
            return parse_answer(&body).map(drop);
        }

        match status.as_u16() {
            401 => Err(Error::text(
                "gobrake: unauthorized: invalid project id or key",
            )),
            429 => {
                if let Some(delay) = delay {
                    self.rate_limit_reset
                        .store(now.saturating_add(delay), Ordering::Release);
                }
                Err(answer_message(&body))
            }
            420 => Err(Error::text("gobrake: account is rate limited")),
            413 => Err(too_big()),
            400 => Err(answer_message(&body)),
            code => {
                if matches!(code, 404 | 408 | 409 | 410 | 500 | 502 | 504) {
                    self.add_to_backlog(notice, backlog_period);
                }
                Err(unexpected_status(status))
            }
        }
    }

    async fn post(&self, notice: String) -> Result<reqwest::Response> {
        let url = format!(
            "{}/api/v3/projects/{}/notices",
            self.host.lock().unwrap_or_else(PoisonError::into_inner),
            self.project_id
        );

        self.client
            .post(url)
            .header(AUTHORIZATION, format!("Bearer {}", self.project_key))
            .header(CONTENT_TYPE, "application/json")
            .header(USER_AGENT, format!("{NOTIFIER_NAME}/{NOTIFIER_VERSION}"))
            .body(notice)
            .send()
            .await
            .map_err(Error::new)
    }

    /// Keeps the notice and sends the backlog once more after `period`.
    ///
    /// `gobrake` does the same, but the task that got the answer then sleeps and
    /// flushes forever and never frees its place among the senders, so after a
    /// few such answers it reports nothing. Here a task of its own waits.
    fn add_to_backlog(self: &Arc<Self>, notice: String, period: Duration) {
        {
            let mut backlog = self.backlog.lock().unwrap_or_else(PoisonError::into_inner);
            if backlog.len() >= BACKLOG_SIZE {
                return;
            }
            backlog.push(notice);
        }

        let notifier = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(period).await;
            notifier.flush_backlog().await;
        });
    }

    async fn flush_backlog(&self) {
        let notices =
            std::mem::take(&mut *self.backlog.lock().unwrap_or_else(PoisonError::into_inner));

        for notice in notices {
            let error = match self.post(notice).await {
                Ok(response) if response.status().as_u16() <= 400 => continue,
                Ok(response) => unexpected_status(response.status()),
                Err(err) => err,
            };
            tracing::warn!(source = "airbrake", "Backlog notice failed = {error}");
        }
    }
}

fn too_big() -> Error {
    Error::text("gobrake: notice exceeds 64KB max size limit")
}

fn unexpected_status(status: StatusCode) -> Error {
    Error::text(format!(
        "got unexpected response status={:?}",
        status.to_string()
    ))
}

fn parse_answer(body: &[u8]) -> Result<Value> {
    serde_json::from_slice(body).map_err(Error::new)
}

fn answer_message(body: &[u8]) -> Error {
    match parse_answer(body) {
        Ok(answer) => Error::text(answer["message"].as_str().unwrap_or_default()),
        Err(err) => err,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use imgproxy_errorreport_common::testing::{FakeServer, Response};

    use super::*;

    fn notifier(server: &FakeServer) -> Arc<Notifier> {
        Arc::new(
            Notifier::new(&Config {
                project_id: 42,
                project_key: "key".to_owned(),
                host: server.url.clone(),
                ..Config::default()
            })
            .unwrap(),
        )
    }

    async fn send(notifier: &Arc<Notifier>, notice: &str) -> Result<()> {
        notifier
            .send_notice(notice.to_owned(), Duration::from_millis(20))
            .await
    }

    #[tokio::test]
    async fn answers_of_airbrake() {
        for (status, body, expected) in [
            (201, r#"{"id":"1"}"#, None),
            (200, "no json", Some("expected ident")),
            (401, "", Some("unauthorized")),
            (400, r#"{"message":"bad notice"}"#, Some("bad notice")),
            (413, "", Some("64KB")),
            (420, "", Some("account is rate limited")),
            (503, "", Some("unexpected response status=\"503")),
        ] {
            let server = FakeServer::start(move |_| Response::new(status, body));
            let notifier = notifier(&server);
            let result = send(&notifier, "{}").await;

            match expected {
                None => result.unwrap(),
                Some(expected) => {
                    let err = result.unwrap_err().to_string();
                    assert!(err.contains(expected), "{status}: {err}");
                }
            }
            assert!(notifier.backlog.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn stops_while_rate_limited() {
        let server = FakeServer::start(|_| {
            Response::new(429, r#"{"message":"slow down"}"#).header("X-RateLimit-Delay", "100")
        });
        let notifier = notifier(&server);

        assert_eq!(
            send(&notifier, "{}").await.unwrap_err().to_string(),
            "slow down"
        );
        let err = send(&notifier, "{}").await.unwrap_err().to_string();
        assert_eq!(err, "gobrake: IP is rate limited");

        server.next();
        assert!(server.try_next(Duration::ZERO).is_none());
    }

    /// `git` ends only after a task of the same thread did its part.
    #[tokio::test]
    async fn git_does_not_block_the_runtime() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        let program = dir.path().join("git.sh");
        std::fs::write(
            &program,
            "#!/bin/sh\ntouch started\nfor i in $(seq 100); do\n\
             [ -e go ] && echo the-origin && exit 0\nsleep 0.05\ndone\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();

        let server = FakeServer::start(|_| Response::new(201, "{}"));
        let mut notifier = Arc::into_inner(notifier(&server)).unwrap();
        notifier.notices.root = Some(dir.path().to_owned());
        notifier.notices.git_program = program;
        let notifier = Arc::new(notifier);

        let path = dir.path().to_owned();
        tokio::spawn(async move {
            while !path.join("started").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            std::fs::write(path.join("go"), "").unwrap();
        });

        let report = Report::new(
            &Error::text("boom"),
            None,
            &std::collections::HashMap::new(),
        );
        notifier.send(report, Backtrace::disabled()).await.unwrap();
        assert_eq!(server.next().json()["context"]["repository"], "the-origin");
    }

    #[tokio::test]
    async fn does_not_send_a_big_notice() {
        let server = FakeServer::start(|_| Response::new(200, "{}"));
        let notice = "x".repeat(MAX_NOTICE_LEN + 1);

        assert!(send(&notifier(&server), &notice).await.is_err());
        assert!(server.try_next(Duration::ZERO).is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sends_the_backlog_again() {
        let count = AtomicUsize::new(0);
        let server = FakeServer::start(move |_| {
            let first = count.fetch_add(1, Ordering::Relaxed) == 0;
            Response::new(if first { 500 } else { 201 }, "{}")
        });
        let notifier = notifier(&server);

        let err = send(&notifier, r#"{"n":1}"#).await.unwrap_err();
        assert!(err.to_string().contains("500"), "{err}");

        assert_eq!(server.next().body, server.next().body);
        assert!(notifier.backlog.lock().unwrap().is_empty());
    }
}
