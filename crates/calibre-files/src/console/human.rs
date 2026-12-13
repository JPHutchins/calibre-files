// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! What only a person at a terminal sees.

use calibre_files_frontend::Question;

/// ```
/// # use calibre_files::console::human::asked;
/// # use calibre_files_frontend::Question;
/// let question = Question { books: 1, device: Default::default(), from: "10.0.0.2".parse().unwrap() };
/// assert_eq!(asked(&question), "Send 1 book(s) to \"\" at 10.0.0.2? [y/N] ");
/// ```
#[must_use]
pub fn asked(question: &Question) -> String {
    format!("{question} [y/N] ")
}
