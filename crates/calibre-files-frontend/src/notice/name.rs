// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::BookFile;

/// ```
/// # use calibre_files_frontend::file_name;
/// # use calibre_files_core::BookFile;
/// assert_eq!(file_name(&BookFile("/books/Dune - Herbert.epub".into())), "Dune - Herbert.epub");
/// ```
#[must_use]
pub fn file_name(book: &BookFile) -> &str {
    use std::path::Path;

    Path::new(&*book.0)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(&book.0)
}
