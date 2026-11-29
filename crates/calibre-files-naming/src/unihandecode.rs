// SPDX-License-Identifier: GPL-3.0-only AND MIT
// SPDX-FileCopyrightText: 2010-2011 Hiroshi Miura <miurahr@linux.com>
// SPDX-FileCopyrightText: 2009 John Schember <john@nachtimwald.com>
// SPDX-FileCopyrightText: 2007 Russell Norris
// SPDX-FileCopyrightText: 2001 Sean M. Burke <sburke@cpan.org>
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/ebooks/unihandecode/{__init__,unidecoder}.py.
//
// Copyright (c) 2007 Russell Norris
//
// Permission is hereby granted, free of charge, to any person
// obtaining a copy of this software and associated documentation
// files (the "Software"), to deal in the Software without
// restriction, including without limitation the rights to use,
// copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the
// Software is furnished to do so, subject to the following
// conditions:
//
// The above copyright notice and this permission notice shall be
// included in all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
// EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES
// OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
// NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
// HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
// WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
// FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
// OTHER DEALINGS IN THE SOFTWARE.

use std::sync::LazyLock;

use unicode_normalization::UnicodeNormalization;

use crate::tables;

static CODEPOINTS: LazyLock<tables::Table<u32, Box<str>>> = LazyLock::new(|| {
    tables::sorted(
        tables::UNIHANDECODE
            .lines()
            .filter_map(|line| line.split_once('\t'))
            .filter_map(|(codepoint, value)| {
                u32::from_str_radix(codepoint, 16)
                    .ok()
                    .zip(tables::unhex(value))
            }),
    )
});

/// calibre's `Unihandecoder` for its "zh and others" languages: NFKC, then each non-ASCII char
/// becomes its table entry, or `?` without one.
///
/// ```
/// use calibre_files_naming::ascii_text;
///
/// assert_eq!(ascii_text("Ångström"), "Angstrom");
/// assert_eq!(ascii_text("测试"), "Ce Shi ");
/// assert_eq!(ascii_text("ﬁ"), "fi");
/// assert_eq!(ascii_text("😀"), "?");
/// ```
#[must_use]
pub fn ascii_text(text: &str) -> String {
    text.nfkc()
        .map(|character| match character {
            _ if character.is_ascii() => character.to_string(),
            _ => CODEPOINTS
                .binary_search_by_key(&u32::from(character), |(codepoint, _)| *codepoint)
                .ok()
                .and_then(|index| CODEPOINTS.get(index))
                .map_or_else(|| String::from("?"), |(_, value)| value.to_string()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::CODEPOINTS;

    #[test]
    fn every_table_line_parses() {
        assert_eq!(
            CODEPOINTS.len(),
            crate::tables::UNIHANDECODE.lines().count()
        );
    }
}
