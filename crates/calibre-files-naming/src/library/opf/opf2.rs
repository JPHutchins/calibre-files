// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2008 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2008 Ashish Kulkarni <kulkarni.ashish@gmail.com>
// SPDX-FileCopyrightText: 2006 Søren Roug, European Environment Agency
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/ebooks/metadata/opf2.py: the OPF class's title, title_sort,
// authors, author_sort, languages, series and series_index, with its case-insensitive matching on
// element names.

use calibre_files_book::{Element, MetadataTree};

use super::{
    DEFAULT_SERIES_INDEX, OPF, Read, attribute, file_as, name_contains, name_ends_with, text,
};
use crate::LibrarySeries;
use crate::language::canonicalize_lang;
use crate::python::{collapse_whitespace, float, strip};
use crate::sorting::string_to_authors;

fn roles(element: &Element) -> (Option<&str>, Option<&str>) {
    (
        attribute(element, None, "role"),
        attribute(element, Some(OPF), "role"),
    )
}

pub(super) fn read(metadata: &MetadataTree) -> Read {
    let elements = &metadata.descendants;
    let titles: Vec<&Element> = elements
        .iter()
        .filter(|element| name_contains(element, "title"))
        .collect();
    let creators = |wanted: &str, or_unroled: bool| -> Vec<&Element> {
        elements
            .iter()
            .filter(|element| name_contains(element, "creator"))
            .filter(|element| match roles(element) {
                (None, None) => or_unroled,
                (plain, namespaced) => plain == Some(wanted) || namespaced == Some(wanted),
            })
            .collect()
    };
    let authors = creators("aut", true);
    let credited = if authors.is_empty() {
        creators("edt", false)
    } else {
        authors
    };
    Read {
        title: titles
            .iter()
            .map(|title| strip(text(title)))
            .find(|title| !title.is_empty())
            .map(collapse_whitespace),
        title_sort: elements
            .iter()
            .rfind(|element| {
                name_ends_with(element, "title_sort")
                    || (name_ends_with(element, "meta")
                        && attribute(element, None, "name")
                            .is_some_and(|name| name.eq_ignore_ascii_case("calibre:title_sort")))
            })
            .map(|element| strip(text(element)).to_owned())
            .or_else(|| {
                titles
                    .iter()
                    .filter_map(|title| file_as(title))
                    .next_back()
                    .map(str::to_owned)
            })
            .map(|title_sort| strip(&title_sort).to_owned())
            .filter(|title_sort| !title_sort.is_empty()),
        authors: credited
            .iter()
            .flat_map(|creator| string_to_authors(text(creator)))
            .collect(),
        author_sort: credited
            .iter()
            .find_map(|creator| file_as(creator))
            .map(str::to_owned),
        languages: elements
            .iter()
            .filter(|element| element.name.local.as_str() == "language")
            .map(|element| strip(text(element)))
            .filter(|language| !language.is_empty())
            .filter_map(|language| canonicalize_lang(language).map(String::from))
            .collect(),
        series: series(metadata),
    }
}

/// `MetadataField`'s lookup: the last element whose name ends with `field`, or a `meta` named
/// `calibre:<field>`.
fn field<'tree>(metadata: &'tree MetadataTree, field: &str) -> Option<&'tree Element> {
    metadata.descendants.iter().rfind(|element| {
        name_ends_with(element, field)
            || (name_ends_with(element, "meta")
                && attribute(element, None, "name")
                    .is_some_and(|name| name.eq_ignore_ascii_case(&format!("calibre:{field}"))))
    })
}

/// `series`, and `series_index` as a float, 1 when absent or unreadable.
fn series(metadata: &MetadataTree) -> Option<LibrarySeries> {
    field(metadata, "series").map(|series| LibrarySeries {
        name: strip(text(series)).to_owned(),
        index: field(metadata, "series_index")
            .and_then(|index| float(text(index)))
            .unwrap_or(DEFAULT_SERIES_INDEX),
    })
}
