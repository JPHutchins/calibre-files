// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2008 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2016 Kovid Goyal <kovid at kovidgoyal.net>
// SPDX-FileCopyrightText: 2008 Ashish Kulkarni <kulkarni.ashish@gmail.com>
// SPDX-FileCopyrightText: 2006 Søren Roug, European Environment Agency
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/ebooks/metadata/opf2.py and opf3.py, and parse_opf_version
// from src/calibre/ebooks/metadata/utils.py, over the elements calibre-files-book extracts.

mod opf2;
mod opf3;

use calibre_files_book::{Element, Package};

use super::LibrarySeries;
use crate::python::strip;

pub(super) const OPF: &str = "http://www.idpf.org/2007/opf";
pub(super) const DC: &str = "http://purl.org/dc/elements/1.1/";
pub(super) const MARC: &str = "http://id.loc.gov/vocabulary/";

/// What the OPF says, before calibre fills in anything missing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Read {
    pub(crate) title: Option<String>,
    pub(crate) title_sort: Option<String>,
    pub(crate) authors: Vec<String>,
    pub(crate) author_sort: Option<String>,
    pub(crate) languages: Vec<String>,
    pub(crate) series: Option<LibrarySeries>,
}

/// calibre's index for a series that names none.
pub(super) const DEFAULT_SERIES_INDEX: f64 = 1.0;

pub(crate) fn read(package: &Package) -> Read {
    match (version(&package.root), &package.metadata) {
        (_, None) => Read::default(),
        (3.., Some(metadata)) => opf3::read(&package.root, metadata),
        (_, Some(metadata)) => opf2::read(metadata),
    }
}

/// `parse_opf_version`'s major number, 2 when the attribute doesn't start with an integer.
fn version(root: &Element) -> u64 {
    attribute(root, None, "version")
        .and_then(|version| {
            strip(version.split('.').next().unwrap_or_default())
                .parse()
                .ok()
        })
        .unwrap_or(2)
}

pub(super) fn attribute<'element>(
    element: &'element Element,
    namespace: Option<&str>,
    local: &str,
) -> Option<&'element str> {
    element
        .attributes
        .iter()
        .find(|attribute| {
            attribute
                .name
                .namespace
                .as_ref()
                .map(calibre_files_book::Text::as_str)
                == namespace
                && attribute.name.local.as_str() == local
        })
        .map(|attribute| attribute.value.as_str())
}

pub(super) fn present(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

pub(super) fn name_contains(element: &Element, needle: &str) -> bool {
    element
        .name
        .qualified
        .as_str()
        .to_lowercase()
        .contains(needle)
}

pub(super) fn name_ends_with(element: &Element, needle: &str) -> bool {
    element
        .name
        .qualified
        .as_str()
        .to_lowercase()
        .ends_with(needle)
}

/// `get_text`: a `meta` element's `content` when it has one, otherwise its text.
pub(super) fn text(element: &Element) -> &str {
    attribute(element, None, "content")
        .filter(|_| name_ends_with(element, "meta"))
        .unwrap_or(element.text.as_str())
}

pub(super) fn file_as(element: &Element) -> Option<&str> {
    present(attribute(element, Some(OPF), "file-as"))
        .or_else(|| present(attribute(element, None, "file-as")))
}
