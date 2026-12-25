use std::collections::BTreeMap;

use aws_lc_rs::hmac;
use base64::prelude::BASE64_STANDARD;
use base64::{DecodeError, Engine};
use http::HeaderMap;
use imgproxy_base::errctx::{Error, Result};
use reqwest::Url;

/// Signs the requests with the key of the storage account.
pub(crate) struct SharedKey {
    account: String,
    key: hmac::Key,
}

impl SharedKey {
    pub(crate) fn new(account: &str, key: &str) -> Result<Self> {
        let key = BASE64_STANDARD.decode(key).map_err(|err| {
            let offset = match err {
                DecodeError::InvalidByte(offset, _)
                | DecodeError::InvalidLastSymbol { offset, .. } => offset,
                _ => key.len(),
            };
            Error::text(format!(
                "decode account key: illegal base64 data at input byte {offset}"
            ))
        })?;

        Ok(Self {
            account: account.to_owned(),
            key: hmac::Key::new(hmac::HMAC_SHA256, &key),
        })
    }

    /// The value of `Authorization` for a GET request.
    pub(crate) fn authorization(&self, url: &Url, headers: &HeaderMap) -> String {
        let signature = hmac::sign(&self.key, self.string_to_sign(url, headers).as_bytes());

        format!(
            "SharedKey {}:{}",
            self.account,
            BASE64_STANDARD.encode(signature)
        )
    }

    fn string_to_sign(&self, url: &Url, headers: &HeaderMap) -> String {
        let text = |name: &str| {
            let value = headers.get(name).and_then(|value| value.to_str().ok());
            value.unwrap_or_default().to_owned()
        };

        // The empty lines stand for headers that the storage does not send.
        let mut out = format!("GET{}", "\n".repeat(12));

        let ms_headers: BTreeMap<_, _> = headers
            .keys()
            .map(|name| name.as_str())
            .filter(|name| name.starts_with("x-ms-"))
            .map(|name| (name, text(name)))
            .collect();
        for (name, value) in ms_headers {
            out += &format!("{name}:{value}\n");
        }

        out += &format!("/{}{}", self.account, url.path());

        let mut params: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (name, value) in url.query_pairs() {
            params.entry(name).or_default().push(value);
        }
        for (name, mut values) in params {
            values.sort();
            out += &format!("\n{}:{}", name.to_lowercase(), values.join(","));
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use http::HeaderName;
    use serde_json::Value;

    use super::*;

    #[test]
    fn same_signatures_as_go() {
        let data: Value = serde_json::from_str(include_str!("../testdata/go.json")).unwrap();
        let key = SharedKey::new("testaccount", "dGVzdGtleQ==").unwrap();

        let mut count = 0;
        for case in data["cases"].as_array().unwrap() {
            // A followed redirect keeps the first signature.
            for request in case["requests"].as_array().unwrap() {
                let path = request["url"].as_str().unwrap();
                // The URL parser resolves the last two.
                if matches!(path, "/other" | "/container/." | "/container/..") {
                    continue;
                }

                let mut headers = HeaderMap::new();
                for (name, value) in request["headers"].as_object().unwrap() {
                    let name: HeaderName = name.parse().unwrap();
                    headers.insert(name, value.as_str().unwrap().parse().unwrap());
                }

                let url = Url::parse(&format!("http://host{path}")).unwrap();
                assert_eq!(
                    key.authorization(&url, &headers),
                    headers["authorization"].to_str().unwrap(),
                    "{path}"
                );
                count += 1;
            }
        }
        assert!(count > 30);
    }
}
