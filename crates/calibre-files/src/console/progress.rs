// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Which progress reports become a line: one at each further tenth of a book, and none sooner
//! than two seconds after the last.

use core::time::Duration;
use std::time::Instant;

use calibre_files_protocol::BookIndex;

pub const SPACING: Duration = Duration::from_secs(2);

/// The last progress line printed, if any.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProgressGate {
    last: Option<Shown>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shown {
    book: BookIndex,
    tenths: u64,
    at: Instant,
}

impl ProgressGate {
    /// The gate after `sent` of `length` bytes of `book` at `now`, and the percentage to print,
    /// when a line is due.
    #[must_use]
    pub fn admit(
        self,
        book: BookIndex,
        sent: u64,
        length: u64,
        now: Instant,
    ) -> (Self, Option<u64>) {
        let tenths = sent
            .saturating_mul(10)
            .checked_div(length)
            .unwrap_or(10)
            .min(10);
        let due = match self.last {
            None => tenths > 0,
            Some(last) => {
                (last.book != book || tenths > last.tenths)
                    && tenths > 0
                    && now.saturating_duration_since(last.at) >= SPACING
            }
        };
        if due {
            (
                Self {
                    last: Some(Shown {
                        book,
                        tenths,
                        at: now,
                    }),
                },
                Some(tenths.saturating_mul(10)),
            )
        } else {
            (self, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::time::Instant;

    use calibre_files_protocol::BookIndex;

    use super::{ProgressGate, SPACING};

    const FIRST: BookIndex = BookIndex(0);
    const SECOND: BookIndex = BookIndex(1);

    /// Feeds `(book, sent, seconds after start)` reports of 1000-byte books through the gate.
    fn printed(reports: &[(BookIndex, u64, u64)]) -> Vec<(BookIndex, u64)> {
        let start = Instant::now();
        reports
            .iter()
            .scan(ProgressGate::default(), |gate, &(book, sent, seconds)| {
                let (next, percent) = gate.admit(
                    book,
                    sent,
                    1000,
                    start.checked_add(Duration::from_secs(seconds)).unwrap(),
                );
                *gate = next;
                Some(percent.map(|percent| (book, percent)))
            })
            .flatten()
            .collect()
    }

    #[test]
    fn a_line_at_each_further_tenth() {
        assert_eq!(
            printed(&[
                (FIRST, 100, 0),
                (FIRST, 150, 3),
                (FIRST, 250, 6),
                (FIRST, 1000, 9)
            ]),
            [(FIRST, 10), (FIRST, 20), (FIRST, 100)]
        );
    }

    #[test]
    fn nothing_before_the_first_tenth() {
        assert_eq!(printed(&[(FIRST, 0, 0), (FIRST, 99, 5)]), []);
    }

    #[test]
    fn never_two_lines_within_the_spacing() {
        assert_eq!(SPACING, Duration::from_secs(2));
        assert_eq!(
            printed(&[(FIRST, 100, 0), (FIRST, 500, 1), (FIRST, 900, 2)]),
            [(FIRST, 10), (FIRST, 90)]
        );
    }

    #[test]
    fn a_new_book_starts_its_tenths_again() {
        assert_eq!(
            printed(&[(FIRST, 1000, 0), (SECOND, 100, 2)]),
            [(FIRST, 100), (SECOND, 10)]
        );
    }

    #[test]
    fn an_empty_book_is_complete() {
        let (_, percent) = ProgressGate::default().admit(FIRST, 0, 0, Instant::now());
        assert_eq!(percent, Some(100));
    }
}
