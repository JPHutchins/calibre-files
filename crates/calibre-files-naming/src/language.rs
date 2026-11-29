// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2009 Kovid Goyal <kovid at kovidgoyal.net>
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/utils/localization.py (canonicalize_lang).

use std::sync::LazyLock;

use crate::tables::{self, Table};

struct Iso639 {
    codes: Box<[Box<str>]>,
    two_to_three: Table<Box<str>, Box<str>>,
    names: Table<Box<str>, Box<str>>,
}

static ISO639: LazyLock<Iso639> = LazyLock::new(|| {
    let rows = || {
        tables::ISO639
            .lines()
            .map(|line| line.split('\t').collect::<Vec<_>>())
    };
    Iso639 {
        codes: tables::sorted(rows().filter_map(|row| match row.as_slice() {
            ["3", code] => Some(((*code).into(), ())),
            _ => None,
        }))
        .iter()
        .map(|(code, ())| Box::clone(code))
        .collect(),
        two_to_three: tables::sorted(rows().filter_map(|row| match row.as_slice() {
            ["2", two, three] => Some(((*two).into(), (*three).into())),
            _ => None,
        })),
        names: tables::sorted(rows().filter_map(|row| match row.as_slice() {
            ["n", name, three] => tables::unhex(name).map(|name| (name, (*three).into())),
            _ => None,
        })),
    }
});

/// calibre's ISO 639-2/T code for a language tag, code or English name.
///
/// ```
/// use calibre_files_naming::canonicalize_lang;
///
/// assert_eq!(canonicalize_lang("en-US").as_deref(), Some("eng"));
/// assert_eq!(canonicalize_lang("DE_at@euro").as_deref(), Some("deu"));
/// assert_eq!(canonicalize_lang(" fra ").as_deref(), Some("fra"));
/// assert_eq!(canonicalize_lang("German").as_deref(), Some("deu"));
/// assert_eq!(canonicalize_lang("ger"), None);
/// assert_eq!(canonicalize_lang("und").as_deref(), Some("und"));
/// assert_eq!(canonicalize_lang("-en"), None);
/// ```
#[must_use]
pub fn canonicalize_lang(raw: &str) -> Option<Box<str>> {
    let lowered = raw.to_lowercase();
    let tag = lowered
        .trim()
        .replace('_', "-")
        .split('-')
        .next()
        .and_then(|head| head.split('@').next())
        .map(str::trim)
        .filter(|tag| !tag.is_empty())
        .map(Box::<str>::from)?;
    match tag.chars().count() {
        2 => tables::lookup(&ISO639.two_to_three, &tag).cloned(),
        3 if ISO639.codes.binary_search(&tag).is_ok() => Some(Box::clone(&tag)),
        _ => None,
    }
    .or_else(|| tables::lookup(&ISO639.names, &tag).cloned())
}

#[cfg(test)]
mod tests {
    use super::ISO639;

    #[test]
    fn every_table_line_parses() {
        assert_eq!(
            ISO639.codes.len() + ISO639.two_to_three.len() + ISO639.names.len(),
            crate::tables::ISO639.lines().count()
        );
    }
}
