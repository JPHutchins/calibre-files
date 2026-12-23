// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::io::{self, Write};

use super::typed;

pub trait Sink {
    fn out(&self, line: &str);
    fn err(&self, line: &str);
    /// Left open on its line for the answer. What was typed before is thrown away where the system
    /// can do that.
    fn ask(&self, question: &str);
}

/// A closed stdout isn't worth failing the send over. The question goes to stderr, beside the
/// warnings, so it reaches the terminal when stdout doesn't.
pub struct Std;

impl Sink for Std {
    fn out(&self, line: &str) {
        drop(writeln!(io::stdout().lock(), "{line}"));
    }

    fn err(&self, line: &str) {
        drop(writeln!(io::stderr().lock(), "calibre-files: {line}"));
    }

    fn ask(&self, question: &str) {
        typed::discard();
        let mut stderr = io::stderr().lock();
        drop(write!(stderr, "{question}").and_then(|()| stderr.flush()));
    }
}
