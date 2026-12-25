//! Port of the Go `server/meta` package: request-scoped metadata for logs,
//! monitoring and error reports.

mod origin;

use std::any::Any;
use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use http::Request;

pub use origin::url_origin;

// Well-known metadata keys, human-readable so they can be used directly as
// error-reporter labels with no translation step.
pub const KEY_REQ_ID: &str = "Request ID";
pub const KEY_IMAGE_URL: &str = "Source Image URL";
pub const KEY_SOURCE_IMAGE_ORIGIN: &str = "Source Image Origin";
pub const KEY_OPTIONS: &str = "Options";

pub type Value = Arc<dyn Any + Send + Sync>;

type Values = HashMap<String, Value>;

/// The metadata and the request that Go keeps in `context.Context`.
///
/// A clone is cheap and shares the values, like passing the same context.
/// [`Meta::new_context`] makes an independent copy.
#[derive(Clone, Default)]
pub struct Meta {
    values: Option<Arc<Mutex<Values>>>,
    request: Option<Arc<Request<()>>>,
    span: Option<Arc<dyn Any + Send + Sync>>,
}

impl Meta {
    /// The counterpart of `context.Background()`: carries no metadata, so
    /// `set` does nothing and `get` finds nothing.
    pub fn background() -> Self {
        Self::default()
    }

    /// Returns a handle whose metadata starts as a copy of this one, so changes
    /// don't leak back. `req` replaces the attached request, `None` keeps it.
    ///
    /// Don't put the result into the extensions of `req` itself: the two would
    /// keep each other alive forever.
    pub fn new_context(&self, req: Option<Arc<Request<()>>>) -> Self {
        let values = self.lock().map(|values| values.clone()).unwrap_or_default();

        Self {
            values: Some(Arc::new(Mutex::new(values))),
            request: req.or_else(|| self.request.clone()),
            span: self.span.clone(),
        }
    }

    /// Returns a handle that shares the metadata, but has another current span.
    pub fn with_span(&self, span: Arc<dyn Any + Send + Sync>) -> Self {
        Self {
            span: Some(span),
            ..self.clone()
        }
    }

    /// The current span of the monitoring, if it is a `T`.
    pub fn span<T: Any>(&self) -> Option<&T> {
        self.span.as_deref()?.downcast_ref()
    }

    fn lock(&self) -> Option<MutexGuard<'_, Values>> {
        self.values
            .as_ref()
            .map(|values| values.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Stores `value` under `key`. The type must be the one that the reader asks
    /// for: store a `String`, not a `&str`.
    pub fn set<T: Any + Send + Sync>(&self, key: &str, value: T) {
        if let Some(mut values) = self.lock() {
            values.insert(key.to_owned(), Arc::new(value));
        }
    }

    /// Returns `None` if `key` is not set or its value is not a `T`.
    pub fn get<T: Any + Clone>(&self, key: &str) -> Option<T> {
        let value = self.lock()?.get(key).cloned()?;
        value.downcast_ref().cloned()
    }

    /// Returns a transformed copy of the metadata; `f` returning `None` (an
    /// empty key in Go) drops the entry.
    pub fn map<V>(
        &self,
        mut f: impl FnMut(&str, &Value) -> Option<(String, V)>,
    ) -> HashMap<String, V> {
        // `f` runs on a snapshot, without the lock.
        let values = self.lock().map(|values| values.clone()).unwrap_or_default();

        values.iter().filter_map(|(k, v)| f(k, v)).collect()
    }

    /// The attached request (Go `RequestFromContext`).
    pub fn request(&self) -> Option<&Arc<Request<()>>> {
        self.request.as_ref()
    }
}

impl fmt::Debug for Meta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Option<Vec<String>> = self.lock().map(|values| values.keys().cloned().collect());

        f.debug_struct("Meta")
            .field("keys", &keys)
            .field("has_request", &self.request.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn request(uri: &str) -> Arc<Request<()>> {
        Arc::new(Request::get(uri).body(()).unwrap())
    }

    fn new_meta() -> Meta {
        Meta::background().new_context(None)
    }

    #[test]
    fn set_get() {
        let meta = new_meta();
        meta.set("key", "value".to_owned());

        assert_eq!(meta.get::<String>("key").as_deref(), Some("value"));
    }

    #[test]
    fn get_missing_key() {
        assert_eq!(new_meta().get::<String>("missing"), None);
    }

    #[test]
    fn get_wrong_type() {
        let meta = new_meta();
        meta.set("key", 123);

        assert_eq!(meta.get::<String>("key"), None);
    }

    #[test]
    fn set_get_no_meta() {
        let meta = Meta::background();
        meta.set("key", "value".to_owned());

        assert_eq!(meta.get::<String>("key"), None);
    }

    #[test]
    fn map() {
        let meta = new_meta();
        meta.set("a", 1);
        meta.set("b", 2);

        let out = meta.map(|key, value| {
            (key != "a").then(|| (key.to_owned(), *value.downcast_ref::<i32>().unwrap()))
        });

        assert_eq!(out, HashMap::from([("b".to_owned(), 2)]));
    }

    #[test]
    fn map_no_meta() {
        let out = Meta::background().map(|key, value| Some((key.to_owned(), value.clone())));

        assert!(out.is_empty());
    }

    #[test]
    fn new_context_from_context() {
        let req = request("/test");
        let meta = Meta::background().new_context(Some(req.clone()));
        meta.set("key", "value".to_owned());

        assert_eq!(meta.get::<String>("key").as_deref(), Some("value"));
        assert!(Arc::ptr_eq(&req, meta.request().unwrap()));
    }

    #[test]
    fn new_context_nil_request() {
        assert!(new_meta().request().is_none());
        assert!(Meta::background().request().is_none());
    }

    #[test]
    fn new_context_preserves_request_when_nil() {
        let req = request("/test");
        let child = Meta::background()
            .new_context(Some(req.clone()))
            .new_context(None);

        assert!(Arc::ptr_eq(&req, child.request().unwrap()));
    }

    #[test]
    fn new_context_overrides_request_when_non_nil() {
        let req2 = request("/second");
        let child = Meta::background()
            .new_context(Some(request("/first")))
            .new_context(Some(req2.clone()));

        assert!(Arc::ptr_eq(&req2, child.request().unwrap()));
    }

    #[test]
    fn concurrent_access() {
        let meta = new_meta();

        thread::scope(|s| {
            for i in 0..100 {
                let meta = &meta;
                s.spawn(move || meta.set("key", i));
                s.spawn(|| meta.map(|key, value| Some((key.to_owned(), value.clone()))));
            }
        });

        assert!((0..100).contains(&meta.get::<i32>("key").unwrap()));
    }

    #[test]
    fn clone_shares_values() {
        let mut extensions = http::Extensions::new();
        let meta = new_meta();
        extensions.insert(meta.clone());
        meta.set("key", "value".to_owned());

        let stored = extensions.get::<Meta>().unwrap();
        assert_eq!(stored.get::<String>("key").as_deref(), Some("value"));
    }

    #[test]
    fn with_span_shares_values() {
        let meta = new_meta();
        assert!(meta.span::<i32>().is_none());

        let child = meta.with_span(Arc::new(1));
        child.set("key", "value".to_owned());

        assert!(meta.span::<i32>().is_none());
        assert_eq!(meta.get::<String>("key").as_deref(), Some("value"));
        assert_eq!(child.span::<i32>(), Some(&1));
        assert!(child.span::<String>().is_none());
        assert_eq!(child.new_context(None).span::<i32>(), Some(&1));
        assert_eq!(child.with_span(Arc::new(2)).span::<i32>(), Some(&2));
    }

    #[test]
    fn new_context_clones_parent_meta() {
        let meta = new_meta();
        meta.set("key", "value".to_owned());

        let child = meta.new_context(None);
        assert_eq!(child.get::<String>("key").as_deref(), Some("value"));
    }

    #[test]
    fn new_context_clone_is_independent() {
        let meta = new_meta();
        meta.set("key", "value".to_owned());

        meta.new_context(None).set("key2", "value2".to_owned());

        assert_eq!(meta.get::<String>("key2"), None);
    }
}
