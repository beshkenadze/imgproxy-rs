use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use hmac::{Hmac, KeyInit, Mac};
use imgproxy_base::errctx::Result;
use sha2::Sha256;

use crate::Checker;
use crate::errors::{new_malformed_signature_error, new_signature_error};

/// Go `base64.RawURLEncoding`, which ignores non-zero trailing bits.
const RAW_URL: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone),
);

impl Checker {
    /// `docs_base_url` stands for the docs URL that Go keeps in the context
    /// (`errctx.DocsBaseURL`); `None` gives the default one.
    pub fn verify_signature(
        &self,
        signature: &str,
        path: &str,
        docs_base_url: Option<&str>,
    ) -> Result<()> {
        let config = &self.config;

        if config.keys.is_empty() || config.salts.is_empty() {
            if signature.contains(':') {
                return Err(new_malformed_signature_error(docs_base_url));
            }

            return Ok(());
        }

        if config.trusted_signatures.iter().any(|s| s == signature) {
            return Ok(());
        }

        // The Go decoder skips line breaks.
        let message_mac = RAW_URL
            .decode(signature.replace(['\r', '\n'], ""))
            .map_err(|_| new_signature_error("Invalid signature encoding"))?;

        // `verify_truncated_left` accepts any prefix of the MAC, so the length
        // has to be checked here.
        let valid = i64::try_from(message_mac.len()) == Ok(config.signature_size)
            && config.keys.iter().zip(&config.salts).any(|(key, salt)| {
                mac_for(path, key, salt)
                    .verify_truncated_left(&message_mac)
                    .is_ok()
            });

        if valid {
            Ok(())
        } else {
            Err(new_signature_error("Invalid signature"))
        }
    }
}

fn mac_for(path: &str, key: &[u8], salt: &[u8]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any size");
    mac.update(salt);

    // The path may come with the leading slash split off.
    if !path.starts_with('/') {
        mac.update(b"/");
    }

    mac.update(path.as_bytes());
    mac
}

#[cfg(test)]
mod tests {
    use imgproxy_env::Env;

    use super::*;
    use crate::{Config, SignatureError};

    const FULL: &str = "oWaL7QoW5TsgbuiS9-5-DI8S3Ibbo1gdB2SteJh3a20";

    fn config() -> Config {
        Config {
            keys: vec![b"test-key".to_vec()],
            salts: vec![b"test-salt".to_vec()],
            ..Config::default()
        }
    }

    fn verify(config: Config, signature: &str, path: &str) -> Result<()> {
        Checker::new(config, &Env::default())
            .unwrap()
            .verify_signature(signature, path, None)
    }

    fn assert_invalid(result: Result<()>, msg: &str) {
        let err = result.unwrap_err();
        assert!(err.is::<SignatureError>());
        assert_eq!(err.to_string(), msg);
        assert_eq!(err.status_code(), 403);
        assert_eq!(err.public_message(), "Forbidden");
        assert!(!err.should_report());
    }

    #[test]
    fn verify_signature() {
        verify(config(), FULL, "asd").unwrap();
        verify(config(), FULL, "/asd").unwrap();
    }

    #[test]
    fn verify_signature_truncated() {
        let config = || Config {
            signature_size: 8,
            ..config()
        };

        // The last two differ from the first in what the Go decoder ignores.
        for signature in ["oWaL7QoW5Ts", "oWaL7QoW5Tt", "oWaL\n7QoW5Ts"] {
            verify(config(), signature, "asd").unwrap();
        }

        assert_invalid(verify(config(), FULL, "asd"), "Invalid signature");
        assert_invalid(verify(config(), "oQ", "asd"), "Invalid signature");
        assert_invalid(verify(config(), "", "asd"), "Invalid signature");
    }

    #[test]
    fn verify_signature_invalid() {
        assert_invalid(verify(config(), "oWaL7QoW5Ts", "asd"), "Invalid signature");
    }

    #[test]
    fn verify_signature_invalid_encoding() {
        for signature in ["oWaL7QoW5Ts=", "oWaL7", "a+b_"] {
            assert_invalid(
                verify(config(), signature, "asd"),
                "Invalid signature encoding",
            );
        }
    }

    #[test]
    fn verify_signature_multiple_pairs() {
        let config = || {
            let mut c = config();
            c.keys.push(b"test-key2".to_vec());
            c.salts.push(b"test-salt2".to_vec());
            c
        };

        verify(
            config(),
            "jYz1UZ7j1BCdSzH3pZhaYf0iuz0vusoOTdqJsUT6WXI",
            "asd",
        )
        .unwrap();
        verify(config(), FULL, "asd").unwrap();
        assert_invalid(verify(config(), "dtLwhdnPPis", "asd"), "Invalid signature");
        // The right size, so that it is compared with both MACs.
        assert_invalid(
            verify(
                config(),
                "jYz1UZ7j1BCdSzH3pZhaYf0iuz0vusoOTdqJsUT6WXA",
                "asd",
            ),
            "Invalid signature",
        );
    }

    #[test]
    fn verify_signature_empty_path() {
        assert_invalid(verify(config(), FULL, ""), "Invalid signature");
    }

    #[test]
    fn verify_signature_trusted() {
        let config = || Config {
            trusted_signatures: vec!["truested".to_owned()],
            ..config()
        };

        verify(config(), "truested", "asd").unwrap();
        assert!(verify(config(), "untrusted", "asd").is_err());
    }

    #[test]
    fn verify_signature_disabled() {
        verify(Config::default(), "unsafe", "asd").unwrap();

        let checker = Checker::new(Config::default(), &Env::default()).unwrap();
        for (docs, expected) in [
            (None, "https://docs.imgproxy.net/usage/processing"),
            (Some(""), "https://docs.imgproxy.net/usage/processing"),
            (Some("https://docs.example/"), "https://docs.example/"),
        ] {
            let err = checker
                .verify_signature("rs:fill:1:1", "asd", docs)
                .unwrap_err();
            assert!(err.is::<SignatureError>());
            assert_eq!(err.status_code(), 403);
            assert_eq!(err.public_message(), err.to_string());
            assert_eq!(err.docs_url(), expected);
        }
    }
}
