// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Where book bytes are read from while they stream: the files themselves, or a test's wrapper.

use core::future::Future;
use std::io;
use std::path::PathBuf;

use futures_lite::AsyncRead;

use crate::api::BookFile;

pub trait BookSource {
    type Reader: AsyncRead + Unpin;

    /// Open `file` for reading from its start.
    fn open(&self, file: &BookFile) -> impl Future<Output = io::Result<Self::Reader>>;
}

/// Book files on disk, read through awaited one-shot offloads so the executor never blocks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Files;

impl BookSource for Files {
    type Reader = async_fs::File;

    fn open(&self, file: &BookFile) -> impl Future<Output = io::Result<Self::Reader>> {
        async_fs::File::open(PathBuf::from(&*file.0))
    }
}
