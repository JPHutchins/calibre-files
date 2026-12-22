// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

/// Only for choosing: a reader that connects names its own.
pub const KOREADER_EXTENSIONS: [&str; 21] = [
    "epub", "fb2", "mobi", "azw", "xps", "doc", "docx", "djv", "djvu", "pdf", "cbz", "htm", "html",
    "xhtml", "pdb", "prc", "rtf", "txt", "md", "chm", "zip",
];

/// ```
/// # use calibre_files_frontend::koreader_takes;
/// assert!(koreader_takes("Dune - Herbert.EPUB"));
/// assert!(!koreader_takes("Dune - Herbert.epub.part"));
/// assert!(!koreader_takes("epub"));
/// ```
#[must_use]
pub fn koreader_takes(file_name: &str) -> bool {
    file_name.rsplit_once('.').is_some_and(|(_, extension)| {
        KOREADER_EXTENSIONS
            .iter()
            .any(|taken| taken.eq_ignore_ascii_case(extension))
    })
}
