use std::sync::Arc;

use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use http::{HeaderMap, HeaderValue};
use imgproxy_httpheaders::{ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED, unquote_etag};
use time::OffsetDateTime;
use time::format_description::BorrowedFormatItem;
use time::macros::format_description;

use crate::Config;

/// Go `base64.RawURLEncoding`, which ignores non-zero trailing bits.
const RAW_URL: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone),
);

/// Go `http.TimeFormat`. "GMT" is literal text: like Go, it is printed after
/// the time of any UTC offset without a conversion.
const TIME_FORMAT: &[BorrowedFormatItem<'_>] = format_description!(
    "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"
);

/// The ETag buster check failed: no conditional header may be sent at all.
struct Abort;

/// The conditional headers of a user request.
#[derive(Debug)]
pub struct Request {
    config: Arc<Config>,
    if_modified_since: Option<HeaderValue>,
    if_none_match: Option<HeaderValue>,
    origin_headers: HeaderMap,
}

impl Request {
    pub(crate) fn new(config: Arc<Config>, headers: &HeaderMap) -> Self {
        Self {
            config,
            if_modified_since: get(headers, IF_MODIFIED_SINCE).cloned(),
            if_none_match: get(headers, IF_NONE_MATCH).cloned(),
            origin_headers: HeaderMap::new(),
        }
    }

    /// Sets the headers of the image source response.
    pub fn set_origin_headers(&mut self, headers: HeaderMap) {
        self.origin_headers = headers;
    }

    /// Adds the conditional headers to the source image request if needed.
    pub fn inject_image_request_headers(&self, image_req_headers: &mut HeaderMap) {
        let Ok(etag) = self.compute_etag() else {
            return;
        };

        if let Some(if_modified_since) = self.compute_if_modified_since() {
            image_req_headers.insert(IF_MODIFIED_SINCE, if_modified_since);
        }

        if let Some(etag) = etag {
            image_req_headers.insert(IF_NONE_MATCH, etag);
        }
    }

    /// Adds `Last-Modified` and `ETag` to the headers of the user response.
    pub fn inject_user_response_headers(&self, headers: &mut HeaderMap) {
        if let Some(last_modified) = self.last_modified() {
            headers.insert(LAST_MODIFIED, last_modified);
        }

        if let Some(etag) = self.etag() {
            headers.insert(ETAG, etag);
        }
    }

    fn compute_if_modified_since(&self) -> Option<HeaderValue> {
        let value = self
            .if_modified_since
            .as_ref()
            .filter(|_| self.config.last_modified_enabled)?;

        if let Some(buster) = self.config.last_modified_buster
            && buster >= parse_time(value)?
        {
            return None;
        }

        Some(value.clone())
    }

    fn compute_etag(&self) -> Result<Option<HeaderValue>, Abort> {
        let Some(value) = self
            .if_none_match
            .as_ref()
            .filter(|_| self.config.etag_enabled)
        else {
            return Ok(None);
        };

        if self.config.etag_buster.is_empty() {
            return Ok(Some(value.clone()));
        }

        let encoded = unquote_etag(value.as_bytes())
            .strip_prefix(self.config.etag_buster.as_bytes())
            .and_then(|v| v.strip_prefix(b"/"))
            .ok_or(Abort)?;

        // The quotes are a part of the encoded value.
        let etag = RAW_URL.decode(encoded).map_err(|_| Abort)?;
        if etag.is_empty() {
            return Ok(None);
        }

        // Go passes bytes that are illegal in a header on, and the request to
        // the source fails; here such an ETag counts as an invalid one.
        HeaderValue::from_bytes(&etag).map(Some).map_err(|_| Abort)
    }

    fn last_modified(&self) -> Option<HeaderValue> {
        if !self.config.last_modified_enabled {
            return None;
        }

        // An invalid value is not forwarded.
        let value = get(&self.origin_headers, LAST_MODIFIED)?;
        let last_modified = parse_time(value)?;

        match self.config.last_modified_buster {
            Some(buster) if last_modified < buster => {
                let formatted = buster.format(TIME_FORMAT).ok()?;
                HeaderValue::try_from(formatted).ok()
            }
            _ => Some(value.clone()),
        }
    }

    fn etag(&self) -> Option<HeaderValue> {
        if !self.config.etag_enabled {
            return None;
        }

        let etag = get(&self.origin_headers, ETAG)?;
        if self.config.etag_buster.is_empty() {
            return Some(etag.clone());
        }

        let encoded = RAW_URL.encode(etag);
        HeaderValue::try_from(format!("\"{}/{encoded}\"", self.config.etag_buster)).ok()
    }
}

/// An empty header counts as not set, as in Go.
fn get<'h>(headers: &'h HeaderMap, name: &str) -> Option<&'h HeaderValue> {
    headers.get(name).filter(|v| !v.is_empty())
}

fn parse_time(value: &HeaderValue) -> Option<OffsetDateTime> {
    let (seconds, nanos) = imgproxy_httpheaders::parse_http_time(value.as_bytes())?;
    let nanos = i128::from(seconds) * 1_000_000_000 + i128::from(nanos);
    OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()
}

#[cfg(test)]
mod tests {
    use imgproxy_env::Env;
    use time::macros::datetime;

    use super::*;
    use crate::Factory;

    const BUSTER: Option<OffsetDateTime> = Some(datetime!(2020-01-01 0:00 UTC));
    const BUSTER_FMT: &str = "Wed, 01 Jan 2020 00:00:00 GMT";
    const AFTER_BUSTER: &str = "Wed, 01 Jan 2020 01:00:00 GMT";
    const BEFORE_BUSTER: &str = "Tue, 31 Dec 2019 23:00:00 GMT";

    /// Go `http.ParseTime` does not check the weekday and has no 1970 limit.
    #[test]
    fn parse_time_is_lenient_like_go() {
        let wrong_weekday = HeaderValue::from_static("Mon, 01 Jan 2000 00:00:00 GMT");
        assert_eq!(
            parse_time(&wrong_weekday).unwrap().unix_timestamp(),
            946_684_800
        );

        let before_1970 = HeaderValue::from_static("Fri, 01 Jan 1960 00:00:00 GMT");
        assert_eq!(
            parse_time(&before_1970).unwrap().unix_timestamp(),
            -315_619_200
        );

        // Go keeps the fraction, so this instant is after the buster.
        let fraction = HeaderValue::from_static("Wed, 01 Jan 2020 00:00:00.500 GMT");
        assert!(parse_time(&fraction).unwrap() > BUSTER.unwrap());
    }

    /// "etag1" and "etag2" in base64.
    const ETAG1: &str = "ZXRhZzE";
    const ETAG2: &str = "ZXRhZzI";

    fn config(last_modified: bool, lm_buster: bool, etag: bool, etag_buster: &str) -> Config {
        Config {
            last_modified_enabled: last_modified,
            last_modified_buster: BUSTER.filter(|_| lm_buster),
            etag_enabled: etag,
            etag_buster: etag_buster.to_owned(),
        }
    }

    fn headers(items: &[(&'static str, &str)]) -> HeaderMap {
        items
            .iter()
            .filter(|(_, value)| !value.is_empty())
            .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()))
            .collect()
    }

    fn value<'h>(headers: &'h HeaderMap, name: &str) -> &'h str {
        headers
            .get(name)
            .map_or("", |v| std::str::from_utf8(v.as_bytes()).unwrap())
    }

    /// The `If-Modified-Since` and `If-None-Match` sent to the source.
    fn image_request(config: Config, if_mod: &str, if_none: &str) -> (String, String) {
        let mut req = http::Request::new(());
        *req.headers_mut() = headers(&[(IF_MODIFIED_SINCE, if_mod), (IF_NONE_MATCH, if_none)]);

        let mut result = HeaderMap::new();
        Factory::new(config)
            .unwrap()
            .new_request(&req)
            .inject_image_request_headers(&mut result);

        (
            value(&result, IF_MODIFIED_SINCE).to_owned(),
            value(&result, IF_NONE_MATCH).to_owned(),
        )
    }

    /// The `Last-Modified` and `ETag` sent to the user.
    fn user_response(config: Config, last_modified: &str, etag: &str) -> (String, String) {
        let mut req = Factory::new(config)
            .unwrap()
            .new_request(&http::Request::new(()));
        req.set_origin_headers(headers(&[(LAST_MODIFIED, last_modified), (ETAG, etag)]));

        let mut result = HeaderMap::new();
        req.inject_user_response_headers(&mut result);

        (
            value(&result, LAST_MODIFIED).to_owned(),
            value(&result, ETAG).to_owned(),
        )
    }

    #[test]
    fn inject_image_request_headers() {
        let busted = &format!("buster/{ETAG1}");
        let quoted = &format!("W/\"buster/{ETAG1}\"");
        let line_feed = "buster/Cg";

        for (name, config, if_mod, if_none, want_if_mod, want_if_none) in [
            (
                "all disabled",
                config(false, false, false, ""),
                "",
                "",
                "",
                "",
            ),
            (
                "all disabled, headers present",
                config(false, false, false, ""),
                AFTER_BUSTER,
                "etag1",
                "",
                "",
            ),
            (
                "last modified enabled",
                config(true, false, false, ""),
                AFTER_BUSTER,
                "",
                AFTER_BUSTER,
                "",
            ),
            (
                "etag enabled",
                config(false, false, true, ""),
                "",
                "etag1",
                "",
                "etag1",
            ),
            (
                "etag/lm enabled with no buster",
                config(true, false, true, ""),
                AFTER_BUSTER,
                "etag1",
                AFTER_BUSTER,
                "etag1",
            ),
            (
                "invalid last modified with no buster",
                config(true, false, false, ""),
                "not-a-time",
                "",
                "not-a-time",
                "",
            ),
            (
                "last modified after buster",
                config(true, true, false, ""),
                AFTER_BUSTER,
                "",
                AFTER_BUSTER,
                "",
            ),
            (
                "last modified equals buster",
                config(true, true, false, ""),
                BUSTER_FMT,
                "",
                "",
                "",
            ),
            (
                "last modified before buster",
                config(true, true, false, ""),
                BEFORE_BUSTER,
                "",
                "",
                "",
            ),
            (
                "last modified enabled with buster, invalid header",
                config(true, true, false, ""),
                "not-a-time",
                "",
                "",
                "",
            ),
            (
                "etag buster",
                config(false, false, true, "buster"),
                "",
                busted,
                "",
                "etag1",
            ),
            (
                "etag buster, weak and quoted",
                config(false, false, true, "buster"),
                "",
                quoted,
                "",
                "etag1",
            ),
            (
                "both enabled, but last modified buster check fails, etag still works",
                config(true, true, true, "buster"),
                BEFORE_BUSTER,
                busted,
                "",
                "etag1",
            ),
            (
                "both enabled, if-none-match with invalid base64",
                config(true, true, true, "buster"),
                AFTER_BUSTER,
                "buster/@@@",
                "",
                "",
            ),
            (
                "both enabled, but etag buster different",
                config(true, true, true, "different-buster"),
                AFTER_BUSTER,
                busted,
                "",
                "",
            ),
            (
                "both enabled, but etag with no buster",
                config(true, true, true, "buster"),
                AFTER_BUSTER,
                "W/etag1",
                "",
                "",
            ),
            (
                "etag is illegal in a header",
                config(true, true, true, "buster"),
                AFTER_BUSTER,
                line_feed,
                "",
                "",
            ),
        ] {
            assert_eq!(
                image_request(config, if_mod, if_none),
                (want_if_mod.to_owned(), want_if_none.to_owned()),
                "{name}"
            );
        }
    }

    #[test]
    fn inject_user_response_headers() {
        let busted1 = &format!("\"buster/{ETAG1}\"");
        let busted2 = &format!("\"buster/{ETAG2}\"");

        for (name, config, last_modified, etag, want_last_modified, want_etag) in [
            (
                "all disabled",
                config(false, false, false, ""),
                "",
                "",
                "",
                "",
            ),
            (
                "all disabled, headers present",
                config(false, false, false, ""),
                AFTER_BUSTER,
                "etag1",
                "",
                "",
            ),
            (
                "lastmod enabled no header",
                config(true, false, false, ""),
                "",
                "",
                "",
                "",
            ),
            (
                "lastmod older than buster",
                config(true, true, false, ""),
                BEFORE_BUSTER,
                "",
                BUSTER_FMT,
                "",
            ),
            (
                "lastmod after buster",
                config(true, true, false, ""),
                AFTER_BUSTER,
                "",
                AFTER_BUSTER,
                "",
            ),
            (
                "lastmod invalid value",
                config(true, true, false, ""),
                "not-a-time",
                "",
                "",
                "",
            ),
            (
                "etag enabled empty",
                config(false, false, true, ""),
                "",
                "",
                "",
                "",
            ),
            (
                "etag enabled no buster",
                config(false, false, true, ""),
                "",
                "\"etag1\"",
                "",
                "\"etag1\"",
            ),
            (
                "etag enabled with value",
                config(false, false, true, "buster"),
                "",
                "etag1",
                "",
                busted1,
            ),
            (
                "both enabled, both present, lm older",
                config(true, true, true, "buster"),
                BEFORE_BUSTER,
                "etag2",
                BUSTER_FMT,
                busted2,
            ),
        ] {
            assert_eq!(
                user_response(config, last_modified, etag),
                (want_last_modified.to_owned(), want_etag.to_owned()),
                "{name}"
            );
        }
    }

    #[test]
    fn etag_bytes_survive_a_round_trip() {
        const RAW_ETAG: &[u8] = b"\"caf\xe9\"";

        for etag_buster in ["", "buster"] {
            let factory = Factory::new(config(false, false, true, etag_buster)).unwrap();

            let mut first = factory.new_request(&http::Request::new(()));
            first.set_origin_headers(HeaderMap::from_iter([(
                http::header::ETAG,
                HeaderValue::from_bytes(RAW_ETAG).unwrap(),
            )]));
            let mut response = HeaderMap::new();
            first.inject_user_response_headers(&mut response);

            let mut second = http::Request::new(());
            second
                .headers_mut()
                .insert(IF_NONE_MATCH, response[ETAG].clone());
            let mut image_req = HeaderMap::new();
            factory
                .new_request(&second)
                .inject_image_request_headers(&mut image_req);
            assert_eq!(image_req[IF_NONE_MATCH].as_bytes(), RAW_ETAG);
        }
    }

    #[test]
    fn last_modified_buster_keeps_its_offset() {
        let env = Env::from_pairs([
            ("IMGPROXY_LAST_MODIFIED_BUSTER", "2020-01-01T03:00:00+03:00"),
            ("IMGPROXY_USE_ETAG", "false"),
            ("IMGPROXY_ETAG_BUSTER", "b"),
        ]);
        let config = Config::load_from_env(&env).unwrap();
        assert!(!config.etag_enabled);
        assert_eq!(config.etag_buster, "b");

        let (last_modified, _) = user_response(config, BEFORE_BUSTER, "");
        assert_eq!(last_modified, "Wed, 01 Jan 2020 03:00:00 GMT");
    }
}
