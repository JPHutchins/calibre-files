// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

use calibre_files_core::BookFile;

/// Stands in for a file on a drive that no longer answers.
pub struct Fifo {
    path: PathBuf,
    _writer: Option<File>,
}

impl Fifo {
    /// Nobody writes to it, so opening it doesn't return.
    ///
    /// # Errors
    ///
    /// When the FIFO can't be made, as when `path` exists already.
    pub fn never_opens(path: &Path) -> io::Result<Self> {
        make(path)?;
        Ok(Self {
            path: path.to_owned(),
            _writer: None,
        })
    }

    /// Opening it and reading `bytes` works, but the read after them doesn't return. More
    /// bytes than the pipe holds would block this call.
    ///
    /// # Errors
    ///
    /// As [`Fifo::never_opens`], or when `bytes` can't be written.
    pub fn stops_after(path: &Path, bytes: &[u8]) -> io::Result<Self> {
        use std::io::Write;

        make(path)?;
        let writer = File::options().read(true).write(true).open(path)?;
        (&writer).write_all(bytes)?;
        Ok(Self {
            path: path.to_owned(),
            _writer: Some(writer),
        })
    }

    #[must_use]
    pub fn book(&self) -> BookFile {
        BookFile(self.path.to_string_lossy().into())
    }

    /// Lets go of a thread that is stuck on it. `false` when none is yet.
    #[must_use]
    pub fn lets_go(&self) -> bool {
        use rustix::fs::{Mode, OFlags, open};

        open(&self.path, OFlags::WRONLY | OFlags::NONBLOCK, Mode::empty()).is_ok()
    }
}

fn make(path: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, Mode, mkfifoat};

    Ok(mkfifoat(CWD, path, Mode::RUSR | Mode::WUSR)?)
}

impl Drop for Fifo {
    fn drop(&mut self) {
        let _ = self.lets_go();
    }
}
