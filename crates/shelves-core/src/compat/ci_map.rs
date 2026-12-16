//! A string-keyed map with the behaviour of .NET's `Dictionary<string, V>(StringComparer.OrdinalIgnoreCase)`.

use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::text::ignore_case_key;

/// A map from strings to `V` whose keys compare like .NET's `StringComparer.OrdinalIgnoreCase`.
///
/// It also keeps .NET `Dictionary` enumeration order, which is the order the C# version wrote the
/// entries to JSON: entries come in insertion order, except that an insert after removals reuses the most
/// recently freed slot. [`Clone`] (like C#'s copy constructor) closes the gaps.
/// Updating an existing key keeps the key's original spelling, like the C# indexer.
pub struct CiMap<V> {
    entries: Vec<Option<(String, V)>>,
    /// Freed slots, most recent last.
    free: Vec<usize>,
    /// Case-folded key to slot.
    index: HashMap<String, usize>,
}

impl<V> CiMap<V> {
    /// An empty map.
    pub fn new() -> Self {
        Self { entries: Vec::new(), free: Vec::new(), index: HashMap::new() }
    }

    /// The number of entries (`Count`).
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// True when there are no entries.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    fn slot(&self, key: &str) -> Option<usize> {
        self.index.get(&ignore_case_key(key)).copied()
    }

    /// The value for `key` (any case), or `None`.
    pub fn get(&self, key: &str) -> Option<&V> {
        self.slot(key).and_then(|i| self.entries[i].as_ref()).map(|(_, v)| v)
    }

    /// The value for `key` (any case), mutably.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut V> {
        let i = self.slot(key)?;
        self.entries[i].as_mut().map(|(_, v)| v)
    }

    /// The stored spelling of `key` and its value.
    pub fn get_key_value(&self, key: &str) -> Option<(&str, &V)> {
        self.slot(key).and_then(|i| self.entries[i].as_ref()).map(|(k, v)| (k.as_str(), v))
    }

    /// `ContainsKey`.
    pub fn contains_key(&self, key: &str) -> bool {
        self.slot(key).is_some()
    }

    /// The C# indexer setter (`map[key] = value`): replaces the value of an existing key (keeping the
    /// key's stored spelling), or adds the entry.
    pub fn insert(&mut self, key: impl Into<String>, value: V) {
        let key = key.into();
        let folded = ignore_case_key(&key);
        if let Some(&i) = self.index.get(&folded) {
            if let Some((_, v)) = self.entries[i].as_mut() {
                *v = value;
            }
            return;
        }
        self.add_new(folded, key, value);
    }

    /// `TryAdd`: adds the entry unless the key is already there. Returns whether it was added.
    pub fn try_add(&mut self, key: impl Into<String>, value: V) -> bool {
        let key = key.into();
        let folded = ignore_case_key(&key);
        if self.index.contains_key(&folded) {
            return false;
        }
        self.add_new(folded, key, value);
        true
    }

    fn add_new(&mut self, folded: String, key: String, value: V) {
        let i = match self.free.pop() {
            Some(i) => {
                self.entries[i] = Some((key, value));
                i
            }
            None => {
                self.entries.push(Some((key, value)));
                self.entries.len() - 1
            }
        };
        self.index.insert(folded, i);
    }

    /// `Remove(key, out value)`: takes the entry out and returns its value.
    pub fn remove(&mut self, key: &str) -> Option<V> {
        let i = self.index.remove(&ignore_case_key(key))?;
        self.free.push(i);
        self.entries[i].take().map(|(_, v)| v)
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.free.clear();
        self.index.clear();
    }

    /// Entries in .NET enumeration order, with keys as stored.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.entries.iter().flatten().map(|(k, v)| (k.as_str(), v))
    }

    /// Entries in .NET enumeration order, values mutable.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&str, &mut V)> {
        self.entries.iter_mut().flatten().map(|(k, v)| (k.as_str(), v))
    }

    /// Keys in enumeration order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.iter().map(|(k, _)| k)
    }

    /// Values in enumeration order.
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.iter().map(|(_, v)| v)
    }

    /// Closes the gaps left by removals, keeping the order (what C#'s
    /// `new Dictionary<string, V>(other, StringComparer.OrdinalIgnoreCase)` does).
    pub fn compact(&mut self) {
        if self.free.is_empty() {
            return;
        }
        let entries = std::mem::take(&mut self.entries);
        self.clear();
        for (k, v) in entries.into_iter().flatten() {
            let folded = ignore_case_key(&k);
            self.add_new(folded, k, v);
        }
    }
}

impl<V> Default for CiMap<V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<V: Clone> Clone for CiMap<V> {
    /// A copy without gaps, like C#'s copy constructor.
    fn clone(&self) -> Self {
        self.iter().map(|(k, v)| (k.to_owned(), v.clone())).collect()
    }
}

impl<V: PartialEq> PartialEq for CiMap<V> {
    /// Same keys (ignoring case) with equal values, in any order.
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k) == Some(v))
    }
}

impl<V: fmt::Debug> fmt::Debug for CiMap<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl<K: Into<String>, V> FromIterator<(K, V)> for CiMap<V> {
    /// Inserts each pair in turn with [`CiMap::insert`] (a repeated key keeps its first place and last value).
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let mut m = Self::new();
        m.extend(iter);
        m
    }
}

impl<K: Into<String>, V> Extend<(K, V)> for CiMap<V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, iter: I) {
        for (k, v) in iter {
            self.insert(k, v);
        }
    }
}

impl<V: Serialize> Serialize for CiMap<V> {
    /// A JSON object, entries in enumeration order.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.len()))?;
        for (k, v) in self.iter() {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}

impl<'de, V: Deserialize<'de>> Deserialize<'de> for CiMap<V> {
    /// A JSON object. A repeated key keeps its first place and its last value, as System.Text.Json does.
    /// (Two keys differing only in case made the C# version throw when it loaded the layout; here the later
    /// one's value wins.)
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
            type Value = CiMap<V>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<CiMap<V>, A::Error> {
                let mut m = CiMap::new();
                while let Some((k, v)) = access.next_entry::<String, V>()? {
                    m.insert(k, v);
                }
                Ok(m)
            }
        }
        deserializer.deserialize_map(MapVisitor(PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_reuses_the_latest_freed_slot_like_dotnet() {
        // The same steps as the C# reference (Layout.Home in layout-rich.json): Four, TWO, three.
        let mut m = CiMap::new();
        m.insert("one", 1);
        m.insert("two", 2);
        m.insert("three", 3);
        m.remove("one");
        m.insert("Four", 4);
        let p = m.remove("two").unwrap();
        m.insert("TWO", p);
        assert_eq!(vec!["Four", "TWO", "three"], m.keys().collect::<Vec<_>>());
        m.insert("FOUR", 44);
        assert_eq!(Some(("Four", &44)), m.get_key_value("four"));
        assert!(!m.try_add("three", 0));
        assert_eq!(3, m.len());
    }

    #[test]
    fn clone_and_compact_close_gaps() {
        let mut m: CiMap<i32> = [("a", 1), ("b", 2), ("c", 3)].into_iter().collect();
        m.remove("a");
        m.remove("b");
        let mut c = m.clone();
        c.insert("d", 4);
        assert_eq!(vec!["c", "d"], c.keys().collect::<Vec<_>>());
        m.insert("d", 4); // reuses b's slot, before c
        assert_eq!(vec!["d", "c"], m.keys().collect::<Vec<_>>());
        m.compact();
        m.insert("e", 5);
        assert_eq!(vec!["d", "c", "e"], m.keys().collect::<Vec<_>>());
        assert_eq!(m, [("C", 3), ("E", 5), ("D", 4)].into_iter().collect());
    }
}
