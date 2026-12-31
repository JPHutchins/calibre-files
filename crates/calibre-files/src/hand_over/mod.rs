// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! A right-click starts one program for each selected file. The first of them collects the files of
//! all, and offers them to the window that is open, or to a new one.

mod collect;
mod console;
mod door;

use core::time::Duration;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use calibre_files_frontend::Written;

pub use collect::hand_over;
pub use console::open_a_window;
pub use door::{Door, Opened, opened};

const COLLECTING: &str = "collecting.lock";
const WINDOW: &str = "window.lock";
const OFFER: &str = "offer.json";
const ANSWER: &str = "answer.json";
const UNTAKEN: &str = "untaken.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Waits {
    /// Between two looks at the folder, for the program without a window.
    pub look: Duration,
    /// The same for a window.
    pub window_looks: Duration,
    /// After the last file arrived, until the collection is complete.
    pub quiet: Duration,
    pub collection: Duration,
    pub open_window: Duration,
    pub new_window: Duration,
    pub answer: Duration,
    /// Longer than any collection and its hand-over take.
    pub click_kept: Duration,
    /// No shorter than its collector waits.
    pub offer_kept: Duration,
}

impl Default for Waits {
    fn default() -> Self {
        Self {
            look: Duration::from_millis(25),
            window_looks: Duration::from_millis(200),
            quiet: Duration::from_millis(250),
            collection: Duration::from_secs(10),
            open_window: Duration::from_secs(5),
            new_window: Duration::from_secs(10),
            answer: Duration::from_secs(5),
            click_kept: Duration::from_mins(1),
            offer_kept: Duration::from_secs(15),
        }
    }
}

/// The folder where the programs of one user meet.
#[derive(Clone, Debug)]
pub struct Meeting {
    folder: PathBuf,
}

impl Meeting {
    /// # Errors
    ///
    /// Without a home folder, or when the folder can't be made.
    pub fn of_this_user() -> io::Result<Self> {
        use etcetera::BaseStrategy;

        let base = etcetera::choose_base_strategy().map_err(io::Error::other)?;
        Self::in_folder(
            base.runtime_dir()
                .unwrap_or_else(|| base.cache_dir())
                .join("calibre-files")
                .join("right-click"),
        )
    }

    /// # Errors
    ///
    /// When the folder can't be made, or on Unix, when it is another user's.
    pub fn in_folder(folder: PathBuf) -> io::Result<Self> {
        make_private(&folder)?;
        Ok(Self { folder })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    /// Whole from the moment it is there.
    fn write(&self, name: &str, value: &impl Written) -> io::Result<()> {
        let unfinished = self.path(&format!("{unique}.tmp", unique = unique()));
        fs::write(&unfinished, serde_json::to_vec(value)?)?;
        fs::rename(&unfinished, self.path(name)).inspect_err(|_| drop(fs::remove_file(&unfinished)))
    }

    /// Of all that try, one gets it.
    fn take<T: Written>(&self, name: &str, kept: Duration) -> Option<T> {
        let taken = self.path(&format!("{unique}.taken", unique = unique()));
        fs::rename(self.path(name), &taken).ok()?;
        let value = (!is_older(&taken, kept)).then(|| read(&taken)).flatten();
        drop(fs::remove_file(&taken));
        value
    }

    fn click(&self, file: &Path) -> io::Result<()> {
        use calibre_files_core::BookFile;
        use calibre_files_frontend::Click;

        self.write(
            &format!("click-{unique}.json", unique = unique()),
            &Click {
                book: BookFile(std::path::absolute(file)?.to_string_lossy().into()),
            },
        )
    }

    /// `None` when another program has it. The operating system lets go of it when its program ends,
    /// however it does.
    fn lock(&self, name: &str) -> io::Result<Option<File>> {
        use std::fs::TryLockError;

        let file = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path(name))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }

    fn files(&self) -> impl Iterator<Item = PathBuf> {
        fs::read_dir(&self.folder)
            .into_iter()
            .flatten()
            .filter_map(|entry| Some(entry.ok()?.path()))
    }
}

fn read<T: Written>(path: &Path) -> Option<T> {
    use std::io::Read;

    let most = u64::try_from(T::MOST_BYTES).ok()?.checked_add(1)?;
    let mut json = Vec::new();
    File::open(path)
        .ok()?
        .take(most)
        .read_to_end(&mut json)
        .ok()?;
    T::read(&json)
}

/// Also when its time is as far ahead, since the clock may have been set back.
fn is_older(path: &Path, than: Duration) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified.elapsed().unwrap_or_else(|ahead| ahead.duration()) > than)
}

fn unique() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};

    static MADE: AtomicU64 = AtomicU64::new(0);

    format!(
        "{nanos}-{process}-{made}",
        nanos = nanos(),
        process = std::process::id(),
        made = MADE.fetch_add(1, Ordering::Relaxed)
    )
}

fn nanos() -> u64 {
    use std::time::SystemTime;

    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .and_then(|since| u64::try_from(since.as_nanos()).ok())
        .unwrap_or_default()
}

/// Until `attempt` has something, or the time is up.
fn within<T>(limit: Duration, look: Duration, attempt: impl Fn() -> Option<T>) -> Option<T> {
    use std::time::Instant;

    let begun = Instant::now();
    core::iter::successors(Some(attempt()), |found| {
        (found.is_none() && begun.elapsed() < limit).then(|| {
            std::thread::sleep(look);
            attempt()
        })
    })
    .last()
    .flatten()
}

#[cfg(unix)]
fn make_private(folder: &Path) -> io::Result<()> {
    use std::fs::{DirBuilder, Permissions};
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    fs::set_permissions(folder, Permissions::from_mode(0o700))
}

/// What is in the user's own folders is the user's.
#[cfg(not(unix))]
fn make_private(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)
}

#[cfg(test)]
mod tests;
