//! `Map<String, Value>`, the contents of a JSON object, kept sorted by key.

use crate::Value;
use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::borrow::Borrow;
use std::collections::{BTreeMap, btree_map};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops;

/// Current limit: keys stay sorted (serde_json without `preserve_order`), switch to an insertion-ordered map if a caller needs input order.
/// A JSON object.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Map<K, V> {
    map: BTreeMap<K, V>,
}

pub type Iter<'a> = btree_map::Iter<'a, String, Value>;
pub type IterMut<'a> = btree_map::IterMut<'a, String, Value>;
pub type IntoIter = btree_map::IntoIter<String, Value>;
pub type Keys<'a> = btree_map::Keys<'a, String, Value>;
pub type Values<'a> = btree_map::Values<'a, String, Value>;
pub type ValuesMut<'a> = btree_map::ValuesMut<'a, String, Value>;
pub type IntoValues = btree_map::IntoValues<String, Value>;
pub type VacantEntry<'a> = btree_map::VacantEntry<'a, String, Value>;
pub type OccupiedEntry<'a> = btree_map::OccupiedEntry<'a, String, Value>;
pub type Entry<'a> = btree_map::Entry<'a, String, Value>;

impl Map<String, Value> {
    pub fn new() -> Self {
        Map { map: BTreeMap::new() }
    }

    pub fn with_capacity(_capacity: usize) -> Self {
        Map::new()
    }

    pub fn clear(&mut self) {
        self.map.clear()
    }

    pub fn get<Q: ?Sized + Ord>(&self, key: &Q) -> Option<&Value>
    where
        String: Borrow<Q>,
    {
        self.map.get(key)
    }

    pub fn contains_key<Q: ?Sized + Ord>(&self, key: &Q) -> bool
    where
        String: Borrow<Q>,
    {
        self.map.contains_key(key)
    }

    pub fn get_mut<Q: ?Sized + Ord>(&mut self, key: &Q) -> Option<&mut Value>
    where
        String: Borrow<Q>,
    {
        self.map.get_mut(key)
    }

    pub fn get_key_value<Q: ?Sized + Ord>(&self, key: &Q) -> Option<(&String, &Value)>
    where
        String: Borrow<Q>,
    {
        self.map.get_key_value(key)
    }

    pub fn insert(&mut self, k: String, v: Value) -> Option<Value> {
        self.map.insert(k, v)
    }

    pub fn remove<Q: ?Sized + Ord>(&mut self, key: &Q) -> Option<Value>
    where
        String: Borrow<Q>,
    {
        self.map.remove(key)
    }

    pub fn shift_remove<Q: ?Sized + Ord>(&mut self, key: &Q) -> Option<Value>
    where
        String: Borrow<Q>,
    {
        self.map.remove(key)
    }

    pub fn swap_remove<Q: ?Sized + Ord>(&mut self, key: &Q) -> Option<Value>
    where
        String: Borrow<Q>,
    {
        self.map.remove(key)
    }

    pub fn remove_entry<Q: ?Sized + Ord>(&mut self, key: &Q) -> Option<(String, Value)>
    where
        String: Borrow<Q>,
    {
        self.map.remove_entry(key)
    }

    pub fn append(&mut self, other: &mut Self) {
        self.map.append(&mut other.map)
    }

    pub fn entry<S: Into<String>>(&mut self, key: S) -> Entry<'_> {
        self.map.entry(key.into())
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn iter(&self) -> Iter<'_> {
        self.map.iter()
    }

    pub fn iter_mut(&mut self) -> IterMut<'_> {
        self.map.iter_mut()
    }

    pub fn keys(&self) -> Keys<'_> {
        self.map.keys()
    }

    pub fn values(&self) -> Values<'_> {
        self.map.values()
    }

    pub fn values_mut(&mut self) -> ValuesMut<'_> {
        self.map.values_mut()
    }

    pub fn into_values(self) -> IntoValues {
        self.map.into_values()
    }

    pub fn retain<F: FnMut(&String, &mut Value) -> bool>(&mut self, f: F) {
        self.map.retain(f)
    }

    /// Already sorted; kept so callers written for serde_json compile.
    pub fn sort_keys(&mut self) {}
}

impl fmt::Debug for Map<String, Value> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl Hash for Map<String, Value> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        self.map.len().hash(h);
        for (k, v) in &self.map {
            k.hash(h);
            v.hash(h);
        }
    }
}

impl<Q: ?Sized + Ord> ops::Index<&Q> for Map<String, Value>
where
    String: Borrow<Q>,
{
    type Output = Value;
    fn index(&self, key: &Q) -> &Value {
        self.map.get(key).expect("no entry found for key")
    }
}

impl<Q: ?Sized + Ord> ops::IndexMut<&Q> for Map<String, Value>
where
    String: Borrow<Q>,
{
    fn index_mut(&mut self, key: &Q) -> &mut Value {
        self.map.get_mut(key).expect("no entry found for key")
    }
}

impl IntoIterator for Map<String, Value> {
    type Item = (String, Value);
    type IntoIter = IntoIter;
    fn into_iter(self) -> IntoIter {
        self.map.into_iter()
    }
}

impl<'a> IntoIterator for &'a Map<String, Value> {
    type Item = (&'a String, &'a Value);
    type IntoIter = Iter<'a>;
    fn into_iter(self) -> Iter<'a> {
        self.map.iter()
    }
}

impl<'a> IntoIterator for &'a mut Map<String, Value> {
    type Item = (&'a String, &'a mut Value);
    type IntoIter = IterMut<'a>;
    fn into_iter(self) -> IterMut<'a> {
        self.map.iter_mut()
    }
}

impl FromIterator<(String, Value)> for Map<String, Value> {
    fn from_iter<T: IntoIterator<Item = (String, Value)>>(iter: T) -> Self {
        Map { map: iter.into_iter().collect() }
    }
}

impl Extend<(String, Value)> for Map<String, Value> {
    fn extend<T: IntoIterator<Item = (String, Value)>>(&mut self, iter: T) {
        self.map.extend(iter)
    }
}

impl<const N: usize> From<[(String, Value); N]> for Map<String, Value> {
    fn from(a: [(String, Value); N]) -> Self {
        a.into_iter().collect()
    }
}

impl Serialize for Map<String, Value> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(self.len()))?;
        for (k, v) in self {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

impl<'de> Deserialize<'de> for Map<String, Value> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Map<String, Value>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a map")
            }
            fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
                Ok(Map::new())
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
                let mut m = Map::new();
                while let Some((k, v)) = a.next_entry::<String, Value>()? {
                    m.insert(k, v);
                }
                Ok(m)
            }
        }
        d.deserialize_map(V)
    }
}
