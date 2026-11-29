// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2012 Charles Haley
// SPDX-FileCopyrightText: 2008-2026 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2009 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's src/calibre/devices/smart_device_app/driver.py (_create_upload_path) and
// src/calibre/library/save_to_disk.py (get_component_metadata, get_components), for the template
// `{title} - {authors}`, an extension path length of 37 and an empty application id.

use calibre_files_protocol::Lpath;

use crate::filenames::{ascii_filename, shorten_components_to};
use crate::library::Library;
use crate::python::strip;

/// The lpath calibre's wireless driver sends for `library`, with `extension` including its dot.
///
/// ```
/// use calibre_files_naming::{Library, upload_path};
///
/// let library = Library {
///     title: "The Hobbit".into(),
///     title_sort: "Hobbit, The".into(),
///     authors: vec!["J. R. R. Tolkien".into()],
///     author_sort: "Tolkien, J. R. R.".into(),
///     languages: vec!["eng".into()],
///     series: None,
/// };
/// assert_eq!(upload_path(&library, ".epub"), "Hobbit, The - J. R. R. Tolkien.epub");
/// ```
#[must_use]
pub fn upload_path(library: &Library, extension: &str) -> String {
    upload_path_measured(library, extension).0
}

/// The lpath, and the length it would have had without shortening.
pub(crate) fn upload_path_measured(library: &Library, extension: &str) -> (String, usize) {
    let rendered = format!(
        "{title} - {authors}",
        title = template_value(&library.title_sort),
        authors = template_value(&library.authors.join(" & "))
    );
    let components: Vec<String> = rendered
        .split('/')
        .map(strip)
        .filter(|component| !component.is_empty())
        .map(ascii_filename)
        .collect();
    (
        assemble(&components, extension, true),
        assemble(&components, extension, false).len(),
    )
}

/// The driver's steps after `get_components`, with or without its two shortening passes.
fn assemble(components: &[String], extension: &str, shorten: bool) -> String {
    let first_pass = if shorten {
        shorten_components_to(Lpath::MAX_BYTES.saturating_sub(1), components, false)
    } else {
        components.to_vec()
    };
    let last = first_pass.len().saturating_sub(1);
    let finished: Vec<String> = first_pass
        .iter()
        .enumerate()
        .map(|(index, component)| {
            if index == last {
                with_extension(component, extension)
            } else {
                component.clone()
            }
        })
        .map(|component| remove_trailing_periods(&component))
        .collect();
    if shorten {
        shorten_components_to(Lpath::MAX_BYTES, &finished, true)
    } else {
        finished
    }
    .join("/")
}

/// The last component with the extension, sanitized again, a leading `.` or `_` becoming `x`.
fn with_extension(component: &str, extension: &str) -> String {
    let sanitized = ascii_filename(&format!("{component}{extension}"));
    match sanitized.strip_prefix(['.', '_']) {
        Some(rest) => format!("x{rest}"),
        None => sanitized,
    }
}

/// The template formatter's value: path separators become `_`.
fn template_value(value: &str) -> String {
    value.replace(['/', '\\'], "_")
}

fn remove_trailing_periods(component: &str) -> String {
    match core::iter::successors(Some(component), |trimmed| {
        trimmed.strip_suffix('.').map(strip)
    })
    .last()
    .unwrap_or_default()
    {
        "" => String::from("x"),
        kept => kept.to_owned(),
    }
}
