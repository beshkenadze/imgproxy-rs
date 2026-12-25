//! Port of the Go `options` package: a dynamic key-value store of processing
//! options with a main/child chain.

mod errors;
pub mod keys;
mod value;

use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::panic::panic_any;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::SystemTime;

use errors::new_type_mismatch_error;

pub use errors::TypeMismatchError;
pub use value::{OptionValue, Repr};

/// A stored value. Read it with [`OptionValue::repr`] or [`OptionValue::to_json`].
pub type Value = Arc<dyn OptionValue>;

type Values = HashMap<String, Value>;

/// A handle to a set of option values.
///
/// It behaves like the Go `*Options`: a clone is cheap and shares the values,
/// and changes made through one handle are visible through all of them. The
/// main Options and its descendants share one chain, and a handle is an index
/// in it, so a child keeps its main Options alive.
///
/// A getter that finds a value of another type panics, as in Go. The panic
/// payload is an [`imgproxy_base::errctx::Error`].
#[derive(Clone)]
pub struct Options {
    chain: Arc<RwLock<Vec<Values>>>,
    depth: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self::new()
    }
}

impl Options {
    pub fn new() -> Self {
        Self {
            chain: Arc::new(RwLock::new(vec![Values::new()])),
            depth: 0,
        }
    }

    fn at(&self, depth: usize) -> Self {
        Self {
            chain: Arc::clone(&self.chain),
            depth,
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, Vec<Values>> {
        self.chain.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self) -> RwLockWriteGuard<'_, Vec<Values>> {
        self.chain.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns the main Options, which is itself if this is not a child.
    pub fn main(&self) -> Self {
        self.at(0)
    }

    pub fn child(&self) -> Option<Self> {
        self.has_child().then(|| self.at(self.depth + 1))
    }

    pub fn descendants(&self) -> impl Iterator<Item = Self> {
        std::iter::successors(self.child(), Self::child)
    }

    pub fn has_child(&self) -> bool {
        self.read().len() > self.depth + 1
    }

    /// Creates an empty child, or returns the existing one.
    pub fn add_child(&self) -> Self {
        let mut chain = self.write();
        if chain.len() == self.depth + 1 {
            chain.push(Values::new());
        }

        self.at(self.depth + 1)
    }

    /// The main Options has a depth of 0, its child has a depth of 1, and so on.
    pub fn depth(&self) -> usize {
        self.depth
    }

    fn value(&self, key: &str) -> Option<Value> {
        self.read()[self.depth].get(key).cloned()
    }

    /// Returns the value of `key`, or `def` if the key does not exist.
    ///
    /// # Panics
    ///
    /// Panics if the value is not a `T`.
    pub fn get<T: OptionValue + Clone>(&self, key: &str, def: T) -> T {
        let Some(v) = self.value(key) else {
            return def;
        };

        match downcast::<T>(&*v) {
            Some(v) => v.clone(),
            None => type_mismatch::<T>(key, &*v),
        }
    }

    /// Appends to a slice option, creating it if it does not exist.
    ///
    /// # Panics
    ///
    /// Panics if the value is not a `Vec<T>`.
    pub fn append_to_slice<T: OptionValue + Clone>(
        &self,
        key: &str,
        values: impl IntoIterator<Item = T>,
    ) {
        let mut items: Vec<T> = self.get(key, Vec::new());
        items.extend(values);
        self.set(key, items);
    }

    /// Reports whether a slice option contains `value`.
    ///
    /// # Panics
    ///
    /// Panics if the value of the option is not a `Vec<T>`.
    pub fn slice_contains<T: OptionValue + Clone + PartialEq>(&self, key: &str, value: &T) -> bool {
        self.get(key, Vec::new()).contains(value)
    }

    pub fn set<T: OptionValue>(&self, key: &str, value: T) {
        self.write()[self.depth].insert(key.to_owned(), Arc::new(value));
    }

    /// Copies the value of `key`, if any, to all descendants.
    pub fn propagate(&self, key: &str) {
        let mut chain = self.write();
        let (this, descendants) = chain[self.depth..].split_at_mut(1);

        if let Some(v) = this[0].get(key) {
            for c in descendants {
                c.insert(key.to_owned(), Arc::clone(v));
            }
        }
    }

    pub fn delete(&self, key: &str) {
        self.write()[self.depth].remove(key);
    }

    pub fn delete_by_prefix(&self, prefix: &str) {
        self.write()[self.depth].retain(|k, _| !k.starts_with(prefix));
    }

    pub fn delete_from_descendants(&self, key: &str) {
        for c in &mut self.write()[self.depth + 1..] {
            c.remove(key);
        }
    }

    /// Does nothing if `from_key` does not exist.
    pub fn copy_value(&self, from_key: &str, to_key: &str) {
        let values = &mut self.write()[self.depth];
        if let Some(v) = values.get(from_key).cloned() {
            values.insert(to_key.to_owned(), v);
        }
    }

    pub fn has(&self, key: &str) -> bool {
        self.read()[self.depth].contains_key(key)
    }

    /// # Panics
    ///
    /// Panics if the value is not an integer.
    pub fn get_int(&self, key: &str, def: i64) -> i64 {
        self.get(key, def)
    }

    /// Returns a float value; an integer value is converted.
    ///
    /// # Panics
    ///
    /// Panics if the value is neither a float nor an integer.
    pub fn get_float(&self, key: &str, def: f64) -> f64 {
        let Some(v) = self.value(key) else {
            return def;
        };

        if let Some(v) = downcast::<f64>(&*v) {
            *v
        } else if let Some(v) = downcast::<i64>(&*v) {
            *v as f64
        } else {
            type_mismatch::<f64>(key, &*v)
        }
    }

    /// # Panics
    ///
    /// Panics if the value is not a string.
    pub fn get_string(&self, key: &str, def: &str) -> String {
        self.get(key, def.to_owned())
    }

    /// # Panics
    ///
    /// Panics if the value is not a bool.
    pub fn get_bool(&self, key: &str, def: bool) -> bool {
        self.get(key, def)
    }

    /// Returns `None` where Go returns the zero time.
    ///
    /// # Panics
    ///
    /// Panics if the value is not a time.
    pub fn get_time(&self, key: &str) -> Option<SystemTime> {
        self.has(key).then(|| self.get(key, SystemTime::UNIX_EPOCH))
    }

    /// Returns a copy of the values. If there is a child, the result also has
    /// the values of all descendants, and every key gets a depth prefix:
    /// `0.key` for this Options, `1.key` for its child, and so on.
    pub fn map(&self) -> BTreeMap<String, Value> {
        let chain = self.read();
        let levels = &chain[self.depth..];

        if let [values] = levels {
            return values
                .iter()
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect();
        }

        levels
            .iter()
            .enumerate()
            .flat_map(|(depth, values)| {
                values
                    .iter()
                    .map(move |(k, v)| (format!("{depth}.{k}"), Arc::clone(v)))
            })
            .collect()
    }

    /// Returns [`Options::map`] with every key split by dots into nested maps.
    pub fn nested_map(&self) -> NestedMap {
        let mut nested = NestedMap::new();
        for (k, v) in self.map() {
            nested_map_set(&mut nested, &k, v);
        }

        // An Options without values must still show up under its depth.
        let levels = self.read().len() - self.depth;
        if levels > 1 {
            for depth in 0..levels {
                nested
                    .entry(depth.to_string())
                    .or_insert_with(|| Nested::Map(NestedMap::new()));
            }
        }

        nested
    }

    /// Go `MarshalJSON`.
    pub fn to_json(&self) -> serde_json::Value {
        nested_map_to_json(&self.nested_map())
    }
}

/// Go `String`: the `%v` form of [`Options::map`].
impl fmt::Display for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("map[")?;
        for (i, (k, v)) in self.map().iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{k}:{}", v.repr().to_text())?;
        }
        f.write_str("]")
    }
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Options({self})")
    }
}

pub type NestedMap = BTreeMap<String, Nested>;

/// A node of [`Options::nested_map`].
#[derive(Clone, Debug)]
pub enum Nested {
    Value(Value),
    Map(NestedMap),
}

impl Nested {
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Nested::Value(v) => v.to_json(),
            Nested::Map(m) => nested_map_to_json(m),
        }
    }
}

fn nested_map_to_json(m: &NestedMap) -> serde_json::Value {
    m.iter().map(|(k, v)| (k.clone(), v.to_json())).collect()
}

/// If both `a` and `a.b` exist, the group replaces the value of `a`: the keys
/// come sorted. In Go the winner depends on the random map order.
fn nested_map_set(m: &mut NestedMap, key: &str, value: Value) {
    let Some((group, rest)) = key.split_once('.') else {
        m.insert(key.to_owned(), Nested::Value(value));
        return;
    };

    let node = m
        .entry(group.to_owned())
        .and_modify(|node| {
            if let Nested::Value(_) = node {
                *node = Nested::Map(NestedMap::new());
            }
        })
        .or_insert_with(|| Nested::Map(NestedMap::new()));

    if let Nested::Map(group) = node {
        nested_map_set(group, rest, value);
    }
}

fn downcast<T: OptionValue>(v: &dyn OptionValue) -> Option<&T> {
    (v as &dyn Any).downcast_ref()
}

fn type_mismatch<T>(key: &str, v: &dyn OptionValue) -> ! {
    panic_any(new_type_mismatch_error(
        key,
        v.type_name(),
        std::any::type_name::<T>(),
    ))
}

#[cfg(test)]
mod tests;
