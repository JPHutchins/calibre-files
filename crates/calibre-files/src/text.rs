// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

/// ```
/// # use calibre_files::text::is_unsafe;
/// assert!("\u{1b}\n\u{7f}\u{9b}\u{202e}\u{e0001}".chars().all(is_unsafe));
/// assert!(!"Dune é 書 \\\"".chars().any(is_unsafe));
/// ```
#[must_use]
pub fn is_unsafe(character: char) -> bool {
    use calibre_files_protocol::sanitized;

    character.is_control()
        || sanitized(character.encode_utf8(&mut [0; 4]))
            .next()
            .is_none()
}
