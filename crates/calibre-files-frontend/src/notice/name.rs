// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::path::Path;

use calibre_files_core::BookFile;

/// Only for showing: the file may not be found by it.
///
/// ```
/// # use calibre_files_frontend::file_name;
/// # use calibre_files_core::BookFile;
/// let shown = |path: &str| file_name(&BookFile(path.into()));
/// assert_eq!(shown("/books/Dune - Herbert.epub"), "Dune - Herbert.epub");
/// assert_eq!(shown("/books/Du\u{1b}[31mne\n\u{202e}.epub"), "Dune .epub");
/// assert_eq!(shown("/bo\u{1b}]0;oks/Dune.epub"), "Dune.epub");
/// assert_eq!(shown("/books/\u{1b}]0;Dune.epub"), "\\u{1b}]0;Dune.epub");
/// assert_eq!(shown("bo\u{1b}[31moks/.."), "books/..");
/// ```
#[must_use]
pub fn file_name(book: &BookFile) -> String {
    last_part(&book.0)
}

pub(crate) fn last_part(path: &str) -> String {
    let path = Path::new(path);
    path.file_name().map_or_else(
        || shown_path(path),
        |name| shown_part(&name.to_string_lossy()),
    )
}

/// Only for showing: the file may not be found by it. Each part is cleaned on its own, so an
/// unfinished escape sequence in one can't swallow the next.
///
/// ```
/// # use std::path::Path;
/// # use calibre_files_frontend::shown_path;
/// let shown = |path: &str| shown_path(Path::new(path));
/// assert_eq!(shown("/books//Dune.epub"), "/books//Dune.epub");
/// assert_eq!(shown("bo\u{1b}]0;oks/Du\u{9b}31mne.epub"), "bo/Dune.epub");
/// assert_eq!(shown("books\u{1b}/Dune.epub"), "books/Dune.epub");
/// assert_eq!(shown("/\u{1b}]0;books/\n/Dune.epub"), "/\\u{1b}]0;books/\\n/Dune.epub");
/// assert_eq!(shown(""), "");
/// ```
#[must_use]
pub fn shown_path(path: &Path) -> String {
    use std::path::is_separator;

    path.to_string_lossy()
        .split_inclusive(is_separator)
        .map(|part| {
            let name = part.trim_end_matches(is_separator);
            shown_part(name) + part.strip_prefix(name).unwrap_or_default()
        })
        .collect()
}

fn shown_part(name: &str) -> String {
    use calibre_files_core::sanitized;

    let clean: String = sanitized(name).collect();
    if clean.trim().is_empty() {
        name.escape_debug().to_string()
    } else {
        clean
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn controls_are_never_shown_between_letters_or_alone() {
        use std::path::Path;

        use calibre_files_core::sanitized;

        use super::shown_path;

        let unsafe_in = |shown: &str| {
            shown.chars().any(|character| {
                character.is_control() || sanitized(character.encode_utf8(&mut [0; 4])).count() == 0
            })
        };
        let shown_unsafe: Vec<char> = ('\0'..='\u{1ffff}')
            .chain('\u{e0000}'..='\u{e0fff}')
            .filter(|character| {
                unsafe_in(&shown_path(Path::new(&format!(
                    "a{character}b/{character}"
                ))))
            })
            .collect();
        assert_eq!(shown_unsafe, []);
    }
}
