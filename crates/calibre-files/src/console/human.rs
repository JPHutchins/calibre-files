// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_frontend::Question;

/// ```
/// # use calibre_files::console::human::asked;
/// # use calibre_files_frontend::Question;
/// let question = Question::Send { books: Some(1), device: Default::default(), from: "192.0.2.42".parse().unwrap() };
/// assert_eq!(asked(&question), "Send 1 book(s) to \"\" at 192.0.2.42? [y/N] ");
/// ```
#[must_use]
pub fn asked(question: &Question) -> String {
    format!("{question} [y/N] ")
}
