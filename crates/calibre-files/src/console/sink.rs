// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Where the console's lines go.

use std::io::{self, Write};

pub trait Sink {
    fn out(&self, line: &str);
    fn err(&self, line: &str);
    /// The question, left open on its line for the answer.
    fn ask(&self, question: &str);
}

/// This process's stdout and stderr. A closed stdout isn't worth failing the send over. The
/// question goes to stderr, beside the warnings, so it reaches the terminal when stdout doesn't.
pub struct Std;

impl Sink for Std {
    fn out(&self, line: &str) {
        drop(writeln!(io::stdout().lock(), "{line}"));
    }

    fn err(&self, line: &str) {
        drop(writeln!(io::stderr().lock(), "calibre-files: {line}"));
    }

    fn ask(&self, question: &str) {
        let mut stderr = io::stderr().lock();
        drop(write!(stderr, "{question}").and_then(|()| stderr.flush()));
    }
}
