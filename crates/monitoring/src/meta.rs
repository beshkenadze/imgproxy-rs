use std::collections::HashMap;
use std::sync::Arc;

use imgproxy_options::Options;

/// Prepended to every monitoring metadata key.
pub const META_PREFIX: &str = "imgproxy.";

/// Metadata of a request or a span. The value of the options key is an
/// `imgproxy_options` map (`BTreeMap<String, Value>`).
pub type Meta = HashMap<String, imgproxy_meta::Value>;

/// Translates the metadata of `ctx` to the monitoring key names. If `keys` is
/// not empty, only the `imgproxy_meta` keys named in it are included.
///
/// Go `NewMetaFromContext`. The options are recognized if they are stored as
/// an [`Options`] value.
pub fn new_meta_from_context(ctx: &imgproxy_meta::Meta, keys: &[&str]) -> Meta {
    ctx.map(|key, value| {
        if !keys.is_empty() && !keys.contains(&key) {
            return None;
        }

        // Monitoring wants options in its flat map form.
        let value = match value.downcast_ref::<Options>() {
            Some(o) => Arc::new(o.map()),
            None => value.clone(),
        };

        Some((meta_key(key), value))
    })
}

/// Formats a metadata key with the standard prefix.
pub fn meta_key(key: &str) -> String {
    format!("{META_PREFIX}{}", key.replace(' ', "_").to_lowercase())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use imgproxy_meta::{KEY_IMAGE_URL, KEY_OPTIONS, KEY_REQ_ID, KEY_SOURCE_IMAGE_ORIGIN};

    use super::*;

    fn context() -> imgproxy_meta::Meta {
        imgproxy_meta::Meta::background().new_context(None)
    }

    fn text<'a>(meta: &'a Meta, key: &str) -> &'a str {
        meta[&meta_key(key)].downcast_ref::<String>().unwrap()
    }

    fn assert_options(meta: &Meta) {
        let map = meta[&meta_key(KEY_OPTIONS)]
            .downcast_ref::<BTreeMap<String, imgproxy_options::Value>>()
            .unwrap();
        assert_eq!(map.keys().collect::<Vec<_>>(), ["width"]);
    }

    fn options() -> Options {
        let o = Options::new();
        o.set("width", 10_i64);
        o
    }

    #[test]
    fn new_meta_from_context_no_meta() {
        assert!(new_meta_from_context(&imgproxy_meta::Meta::background(), &[]).is_empty());
    }

    #[test]
    fn new_meta_from_context_translates_known_keys() {
        let ctx = context();
        ctx.set(KEY_REQ_ID, "abc123".to_owned());
        ctx.set(KEY_IMAGE_URL, "http://example.com/image.jpg".to_owned());
        ctx.set(KEY_SOURCE_IMAGE_ORIGIN, "http://example.com".to_owned());
        ctx.set(KEY_OPTIONS, options());

        let m = new_meta_from_context(&ctx, &[]);

        assert_eq!(m.len(), 4);
        assert_eq!(meta_key(KEY_REQ_ID), "imgproxy.request_id");
        assert_eq!(text(&m, KEY_REQ_ID), "abc123");
        assert_eq!(text(&m, KEY_IMAGE_URL), "http://example.com/image.jpg");
        assert_eq!(text(&m, KEY_SOURCE_IMAGE_ORIGIN), "http://example.com");
        assert_options(&m);
    }

    #[test]
    fn new_meta_from_context_skips_unset_keys() {
        let ctx = context();
        ctx.set(KEY_IMAGE_URL, "http://example.com/image.jpg".to_owned());

        let m = new_meta_from_context(&ctx, &[]);

        assert_eq!(m.len(), 1);
        assert_eq!(text(&m, KEY_IMAGE_URL), "http://example.com/image.jpg");
    }

    #[test]
    fn new_meta_from_context_filters_by_keys() {
        let ctx = context();
        ctx.set(KEY_IMAGE_URL, "http://example.com/image.jpg".to_owned());
        ctx.set(KEY_SOURCE_IMAGE_ORIGIN, "http://example.com".to_owned());
        ctx.set(KEY_OPTIONS, options());

        let m = new_meta_from_context(&ctx, &[KEY_OPTIONS]);

        assert_eq!(m.len(), 1);
        assert_options(&m);
    }

    #[test]
    fn new_meta_from_context_includes_req_id_when_requested() {
        let ctx = context();
        ctx.set(KEY_REQ_ID, "abc123".to_owned());
        ctx.set(KEY_IMAGE_URL, "http://example.com/image.jpg".to_owned());

        let m = new_meta_from_context(&ctx, &[KEY_REQ_ID, KEY_IMAGE_URL]);

        assert_eq!(m.len(), 2);
        assert_eq!(text(&m, KEY_REQ_ID), "abc123");
        assert_eq!(text(&m, KEY_IMAGE_URL), "http://example.com/image.jpg");
    }
}
