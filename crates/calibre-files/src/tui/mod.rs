// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! The TUI: the session drawn whole on the terminal, from the view and the notices so far.

mod books;
mod dialog;
mod notices;
pub mod screen;
mod wrap;

/// Text from outside, such as a file name, made safe to show.
fn clean(text: &str) -> String {
    calibre_files_protocol::sanitized(text).collect()
}
