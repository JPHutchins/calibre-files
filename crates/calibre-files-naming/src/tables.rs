// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The calibre tables nix generates from the pinned calibre; see `nix/calibre-tables.py`.

pub(crate) const UNIHANDECODE: &str =
    include_str!(concat!(env!("CALIBRE_FILES_TABLES"), "/unihandecode.tsv"));
pub(crate) const ISO639: &str = include_str!(concat!(env!("CALIBRE_FILES_TABLES"), "/iso639.tsv"));
pub(crate) const DECIMAL: &str =
    include_str!(concat!(env!("CALIBRE_FILES_TABLES"), "/decimal.tsv"));

pub(crate) type Table<K, V> = Box<[(K, V)]>;

pub(crate) fn sorted<K: Ord, V>(entries: impl Iterator<Item = (K, V)>) -> Table<K, V> {
    let mut entries: Vec<_> = entries.collect();
    entries.sort_by(|(left, _), (right, _)| left.cmp(right));
    entries.into_boxed_slice()
}

pub(crate) fn lookup<'table, K: Ord + ?Sized, V>(
    table: &'table [(Box<K>, V)],
    key: &K,
) -> Option<&'table V> {
    table
        .binary_search_by(|(candidate, _)| (**candidate).cmp(key))
        .ok()
        .and_then(|index| table.get(index))
        .map(|(_, value)| value)
}

pub(crate) fn unhex(hex: &str) -> Option<Box<str>> {
    hex.len().is_multiple_of(2).then_some(())?;
    String::from_utf8(
        hex.as_bytes()
            .chunks(2)
            .map(|pair| {
                core::str::from_utf8(pair)
                    .ok()
                    .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            })
            .collect::<Option<Vec<u8>>>()?,
    )
    .ok()
    .map(String::into_boxed_str)
}

#[cfg(test)]
mod tests {
    use super::unhex;

    #[test]
    fn unhex_decodes_utf8() {
        assert_eq!(unhex("5a686f6e6720").as_deref(), Some("Zhong "));
        assert_eq!(unhex("").as_deref(), Some(""));
        assert_eq!(unhex("5").as_deref(), None);
        assert_eq!(unhex("zz").as_deref(), None);
        assert_eq!(unhex("ff").as_deref(), None);
    }
}
