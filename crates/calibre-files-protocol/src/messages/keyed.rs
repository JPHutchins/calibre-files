// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use core::fmt;
use core::marker::PhantomData;

use serde::de::{Error as _, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A JSON object whose keys are data, as immutable typed pairs in the order the peer sent them.
///
/// A key sent twice is a decode error.
///
/// ```
/// use calibre_files_protocol::KeyedSlice;
///
/// let lengths: KeyedSlice<String, u32> = serde_json::from_str(r#"{"epub": 4, "cbz": 3}"#).unwrap();
/// assert_eq!(lengths.pairs(), [("epub".to_owned(), 4), ("cbz".to_owned(), 3)]);
/// assert_eq!(serde_json::to_string(&lengths).unwrap(), r#"{"epub":4,"cbz":3}"#);
/// assert!(serde_json::from_str::<KeyedSlice<String, u32>>(r#"{"a": 1, "b": 2, "a": 3}"#).is_err());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct KeyedSlice<K, V>(Box<[(K, V)]>);

impl<K, V> KeyedSlice<K, V> {
    #[must_use]
    pub fn pairs(&self) -> &[(K, V)] {
        &self.0
    }
}

impl<K: Serialize, V: Serialize> Serialize for KeyedSlice<K, V> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        self.0
            .iter()
            .try_for_each(|(key, value)| map.serialize_entry(key, value))?;
        map.end()
    }
}

impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> Deserialize<'de> for KeyedSlice<K, V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(PairsVisitor(PhantomData))
    }
}

struct PairsVisitor<K, V>(PhantomData<(K, V)>);

impl<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>> Visitor<'de> for PairsVisitor<K, V> {
    type Value = KeyedSlice<K, V>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("an object with distinct keys")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        use std::collections::BTreeSet;

        let pairs: Box<[(K, V)]> = Entries(map, PhantomData).collect::<Result<_, _>>()?;
        (pairs
            .iter()
            .map(|(key, _)| key)
            .collect::<BTreeSet<&K>>()
            .len()
            == pairs.len())
        .then_some(KeyedSlice(pairs))
        .ok_or_else(|| A::Error::custom("duplicate key"))
    }
}

/// A [`MapAccess`] as an iterator of its entries, stopping at the first error.
struct Entries<'de, A, K, V>(A, PhantomData<(&'de (), K, V)>);

impl<'de, A: MapAccess<'de>, K: Deserialize<'de>, V: Deserialize<'de>> Iterator
    for Entries<'de, A, K, V>
{
    type Item = Result<(K, V), A::Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next_entry().transpose()
    }
}
