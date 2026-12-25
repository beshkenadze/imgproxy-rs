use std::borrow::Cow;

use http::{HeaderMap, HeaderValue};
use imgproxy_httpheaders::{ACCEPT, DPR, SEC_CH_DPR, SEC_CH_WIDTH, VARY, WIDTH};

use crate::{Config, Features};

const MAX_CLIENT_HINT_DPR: f64 = 8.0;

#[derive(Clone, Debug)]
pub struct Detector {
    config: Config,
    vary: Option<HeaderValue>,
}

impl Detector {
    pub fn new(config: Config) -> Self {
        let mut vary = Vec::new();

        if config.auto_webp
            || config.enforce_webp
            || config.auto_avif
            || config.enforce_avif
            || config.auto_jxl
            || config.enforce_jxl
        {
            vary.push(ACCEPT);
        }

        if config.enable_client_hints {
            vary.extend([SEC_CH_DPR, DPR, SEC_CH_WIDTH, WIDTH]);
        }

        let vary = (!vary.is_empty())
            .then(|| HeaderValue::try_from(vary.join(", ")).expect("header names are ASCII"));

        Self { config, vary }
    }

    pub fn features(&self, header: &HeaderMap) -> Features {
        let config = &self.config;
        let mut f = Features::default();

        let accept = get(header, ACCEPT);

        if (config.auto_webp || config.enforce_webp) && accept.contains("image/webp") {
            f.prefer_webp = true;
            f.enforce_webp = config.enforce_webp;
        }

        if (config.auto_avif || config.enforce_avif) && accept.contains("image/avif") {
            f.prefer_avif = true;
            f.enforce_avif = config.enforce_avif;
        }

        if (config.auto_jxl || config.enforce_jxl) && accept.contains("image/jxl") {
            f.prefer_jxl = true;
            f.enforce_jxl = config.enforce_jxl;
        }

        if !config.enable_client_hints {
            return f;
        }

        f.client_hints_dpr = [SEC_CH_DPR, DPR]
            .iter()
            .filter_map(|name| get(header, name).parse().ok())
            .find(|dpr| *dpr > 0.0 && *dpr <= MAX_CLIENT_HINT_DPR)
            .unwrap_or_default();

        f.client_hints_width = [SEC_CH_WIDTH, WIDTH]
            .iter()
            .filter_map(|name| get(header, name).parse().ok())
            .find(|width| *width > 0)
            .unwrap_or_default();

        f
    }

    /// Sets the `Vary` header according to the enabled features.
    pub fn set_vary(&self, header: &mut HeaderMap) {
        if let Some(vary) = &self.vary {
            header.insert(VARY, vary.clone());
        }
    }
}

/// Go `Header.Get`. The conversion is lossy because a stray byte in one part
/// of `Accept` must not hide the other parts.
fn get<'h>(header: &'h HeaderMap, name: &str) -> Cow<'h, str> {
    header
        .get(name)
        .map_or(Cow::Borrowed(""), |v| String::from_utf8_lossy(v.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    type Headers<'a> = &'a [(&'a str, &'a [u8])];

    fn config(enable: impl FnOnce(&mut Config)) -> Config {
        let mut config = Config::default();
        enable(&mut config);
        config
    }

    fn features(config: Config, headers: Headers<'_>) -> Features {
        let mut map = HeaderMap::new();
        for (name, value) in headers {
            map.insert(
                http::HeaderName::try_from(*name).unwrap(),
                HeaderValue::from_bytes(value).unwrap(),
            );
        }
        Detector::new(config).features(&map)
    }

    #[test]
    fn features_auto_formats() {
        let webp = |prefer_webp, enforce_webp| Features {
            prefer_webp,
            enforce_webp,
            ..Features::default()
        };
        let avif = |prefer_avif, enforce_avif| Features {
            prefer_avif,
            enforce_avif,
            ..Features::default()
        };
        let jxl = |prefer_jxl, enforce_jxl| Features {
            prefer_jxl,
            enforce_jxl,
            ..Features::default()
        };

        for (config, mime, expected) in [
            (config(|c| c.auto_webp = true), "webp", webp(true, false)),
            (config(|c| c.enforce_webp = true), "webp", webp(true, true)),
            (config(|c| c.auto_avif = true), "avif", avif(true, false)),
            (config(|c| c.enforce_avif = true), "avif", avif(true, true)),
            (config(|c| c.auto_jxl = true), "jxl", jxl(true, false)),
            (config(|c| c.enforce_jxl = true), "jxl", jxl(true, true)),
        ] {
            let accept = format!("image/{mime},image/apng,image/*,*/*;q=0.8");
            assert_eq!(
                features(config.clone(), &[("Accept", accept.as_bytes())]),
                expected,
                "{config:?}"
            );
            assert_eq!(
                features(config, &[("Accept", b"image/apng,image/*,*/*;q=0.8")]),
                Features::default()
            );
        }

        assert_eq!(
            features(
                Config::default(),
                &[(
                    "Accept",
                    b"image/webp,image/avif,image/jxl,image/apng,image/*,*/*;q=0.8"
                )]
            ),
            Features::default()
        );
        assert_eq!(
            features(
                config(|c| c.auto_webp = true),
                &[("Accept", b"\xff,image/webp")]
            ),
            webp(true, false)
        );
    }

    #[test]
    fn features_client_hints_dpr() {
        let cases: &[(Headers<'_>, f64)] = &[
            (&[("DPR", b"1.5")], 1.5),
            (&[("Sec-CH-DPR", b"2.0")], 2.0),
            (&[("DPR", b"3.0"), ("Sec-CH-DPR", b"2.5")], 2.5),
            (&[("DPR", b"3.0"), ("Sec-CH-DPR", b"abc")], 3.0),
            (&[("DPR", b"8")], 8.0),
            (&[("DPR", b"-1.0")], 0.0),
            (&[("DPR", b"10.0")], 0.0),
            (&[("DPR", b"NaN")], 0.0),
            (&[("DPR", b"abc")], 0.0),
        ];
        for (headers, client_hints_dpr) in cases {
            assert_eq!(
                features(config(|c| c.enable_client_hints = true), headers),
                Features {
                    client_hints_dpr: *client_hints_dpr,
                    ..Features::default()
                },
                "{headers:?}"
            );
            assert_eq!(features(Config::default(), headers), Features::default());
        }
    }

    #[test]
    fn features_client_hints_width() {
        let cases: &[(Headers<'_>, i64)] = &[
            (&[("Width", b"800")], 800),
            (&[("Sec-CH-Width", b"1024")], 1024),
            (&[("Width", b"1280"), ("Sec-CH-Width", b"1440")], 1440),
            (&[("Width", b"1280"), ("Sec-CH-Width", b"0")], 1280),
            (&[("Width", b"-800")], 0),
            (&[("Width", b"abc")], 0),
        ];
        for (headers, client_hints_width) in cases {
            assert_eq!(
                features(config(|c| c.enable_client_hints = true), headers),
                Features {
                    client_hints_width: *client_hints_width,
                    ..Features::default()
                },
                "{headers:?}"
            );
            assert_eq!(features(Config::default(), headers), Features::default());
        }
    }

    #[test]
    fn set_vary() {
        for (config, expected) in [
            (Config::default(), None),
            (config(|c| c.auto_webp = true), Some("Accept")),
            (config(|c| c.enforce_webp = true), Some("Accept")),
            (config(|c| c.auto_avif = true), Some("Accept")),
            (config(|c| c.enforce_avif = true), Some("Accept")),
            (config(|c| c.auto_jxl = true), Some("Accept")),
            (config(|c| c.enforce_jxl = true), Some("Accept")),
            (
                config(|c| c.enable_client_hints = true),
                Some("Sec-Ch-Dpr, Dpr, Sec-Ch-Width, Width"),
            ),
            (
                config(|c| {
                    c.auto_webp = true;
                    c.enable_client_hints = true;
                }),
                Some("Accept, Sec-Ch-Dpr, Dpr, Sec-Ch-Width, Width"),
            ),
        ] {
            let mut header = HeaderMap::new();
            Detector::new(config).set_vary(&mut header);
            assert_eq!(header.get(VARY).map(|v| v.to_str().unwrap()), expected);
        }
    }
}
