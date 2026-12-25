use aws_smithy_runtime_api::client::http::{
    HttpClient as SmithyHttpClient, HttpConnector, HttpConnectorFuture, HttpConnectorSettings,
    SharedHttpConnector,
};
use aws_smithy_runtime_api::client::orchestrator::{HttpRequest, HttpResponse};
use aws_smithy_runtime_api::client::result::ConnectorError;
use aws_smithy_runtime_api::client::runtime_components::RuntimeComponents;
use aws_smithy_types::body::SdkBody;

/// Lets the SDK send its requests through a `reqwest::Client`.
#[derive(Clone, Debug)]
pub struct HttpClient(reqwest::Client);

impl HttpClient {
    pub fn new(client: reqwest::Client) -> Self {
        Self(client)
    }
}

impl SmithyHttpClient for HttpClient {
    fn http_connector(
        &self,
        settings: &HttpConnectorSettings,
        _: &RuntimeComponents,
    ) -> SharedHttpConnector {
        SharedHttpConnector::new(Connector {
            client: self.0.clone(),
            settings: settings.clone(),
        })
    }
}

#[derive(Debug)]
struct Connector {
    client: reqwest::Client,
    settings: HttpConnectorSettings,
}

impl HttpConnector for Connector {
    fn call(&self, request: HttpRequest) -> HttpConnectorFuture {
        let client = self.client.clone();

        // Only the metadata client sets a read timeout. The connect timeout that
        // every service gets by default does not exist in Go, where the timeouts
        // of the HTTP client are the only ones.
        let timeout = self
            .settings
            .read_timeout()
            .map(|read| read + self.settings.connect_timeout().unwrap_or_default());

        HttpConnectorFuture::new(async move {
            let request = convert_request(request)?;
            let response = client.execute(request);

            let response = match timeout {
                Some(timeout) => tokio::time::timeout(timeout, response)
                    .await
                    .map_err(|err| ConnectorError::timeout(err.into()))?,
                None => response.await,
            };

            convert_response(response.map_err(convert_error)?)
        })
    }
}

fn convert_request(request: HttpRequest) -> Result<reqwest::Request, ConnectorError> {
    let request = request
        .try_into_http1x()
        .map_err(|err| ConnectorError::user(err.into()))?
        .map(|body| match body.bytes() {
            Some(bytes) => reqwest::Body::from(bytes::Bytes::copy_from_slice(bytes)),
            None => reqwest::Body::wrap(body),
        });

    request
        .try_into()
        .map_err(|err: reqwest::Error| ConnectorError::user(err.into()))
}

fn convert_response(response: reqwest::Response) -> Result<HttpResponse, ConnectorError> {
    let response: http::Response<reqwest::Body> = response.into();

    HttpResponse::try_from(response.map(SdkBody::from_body_1_x))
        .map_err(|err| ConnectorError::other(err.into(), None))
}

/// The kind of the error decides whether the SDK repeats the request.
fn convert_error(err: reqwest::Error) -> ConnectorError {
    if err.is_timeout() {
        ConnectorError::timeout(err.into())
    } else if err.is_builder() {
        ConnectorError::user(err.into())
    } else {
        ConnectorError::io(err.into())
    }
}
