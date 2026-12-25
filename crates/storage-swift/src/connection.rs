use std::time::Duration;

use http::HeaderMap;
use http::header::USER_AGENT;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::{Client, RequestBuilder, Response, Url};
use time::OffsetDateTime;
use tokio::sync::Mutex;

use crate::Config;
use crate::auth::{Auth, Session};
use crate::error::{Error, ErrorMap};

const AGENT: &str = "goswift/1.0";
const RETRIES: u32 = 3;
/// A token is replaced so long before its end.
const EARLY_REFRESH: Duration = Duration::from_secs(60);

/// What Go escapes in the path of a URL.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b',')
    .remove(b'/')
    .remove(b':')
    .remove(b';')
    .remove(b'=')
    .remove(b'@');

pub(crate) struct Connection {
    config: Config,
    client: Client,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    auth: Option<Auth>,
    session: Option<Session>,
}

impl Connection {
    pub(crate) fn new(config: &Config, client: Client) -> Self {
        Self {
            config: config.clone(),
            client,
            state: Mutex::default(),
        }
    }

    pub(crate) async fn authenticate(&self) -> Result<(), Error> {
        self.login(&mut *self.state.lock().await).await?;
        Ok(())
    }

    async fn login(&self, state: &mut State) -> Result<(), Error> {
        state.session = None;

        let auth = match &mut state.auth {
            Some(auth) => auth,
            None => state.auth.insert(Auth::new(&self.config)?),
        };

        let mut is_repeated = false;
        let response = loop {
            let response = self.send(auth.request(&self.client, &self.config)).await?;
            match ErrorMap::Auth.check(response).await {
                Err(Error {
                    status: 400 | 401, ..
                }) if !is_repeated => is_repeated = true,
                res => break res?,
            }
        };

        let session = auth.session(response).await?;
        if session.storage_url.is_empty() || session.token.is_empty() || is_expired(&session) {
            return Err(Error::new(
                0,
                "Response didn't have storage url and auth token",
            ));
        }
        state.session = Some(session);

        Ok(())
    }

    /// The URL of the storage and the token, after a new login if it is needed.
    async fn session(&self) -> Result<(String, String), Error> {
        let mut state = self.state.lock().await;

        if state.session.as_ref().is_none_or(is_expired) {
            self.login(&mut state).await?;
        }

        let session = state.session.as_ref();
        Ok(session.map_or_else(Default::default, |session| {
            (session.storage_url.clone(), session.token.clone())
        }))
    }

    /// Returns also an answer with an error status.
    pub(crate) async fn get(
        &self,
        container: &str,
        object: &str,
        headers: &HeaderMap,
    ) -> Result<Response, Error> {
        let mut retries = RETRIES;

        loop {
            let (storage_url, token) = self.session().await?;
            let request = self
                .client
                .get(object_url(&storage_url, container, object)?)
                .headers(headers.clone())
                .header("x-auth-token", token);

            match self.send(request).await {
                Err(_) if retries > 0 => {}
                Ok(response) if response.status() == 401 && retries > 0 => {
                    self.state.lock().await.session = None;
                }
                res => return res,
            }
            retries -= 1;
        }
    }

    /// Waits for the headers of the answer.
    async fn send(&self, request: RequestBuilder) -> Result<Response, Error> {
        let timeout = self.config.connect_timeout.try_into().unwrap_or_default();
        let request = request.header(USER_AGENT, AGENT);

        match tokio::time::timeout(timeout, request.send()).await {
            Ok(res) => Ok(res?),
            Err(_) => Err(Error::timeout()),
        }
    }
}

fn is_expired(session: &Session) -> bool {
    session
        .expires
        .is_some_and(|expires| expires - OffsetDateTime::now_utc() < EARLY_REFRESH)
}

fn object_url(storage_url: &str, container: &str, object: &str) -> Result<Url, Error> {
    let mut url = Url::parse(storage_url)
        .map_err(|err| Error::new(0, format!("parse {storage_url:?}: {err}")))?;

    let base = match url.path() {
        // The parser adds the slash.
        "/" if !storage_url.ends_with('/') => "",
        path => path,
    };
    let path = format!(
        "{base}/{}/{}",
        utf8_percent_encode(container, PATH),
        utf8_percent_encode(object, PATH)
    );
    url.set_path(&path);

    Ok(url)
}
