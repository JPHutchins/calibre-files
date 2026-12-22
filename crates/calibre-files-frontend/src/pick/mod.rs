// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! Choosing books from folders. What is read, and how, is the frontend's.

mod date;
mod formats;
mod order;
#[cfg(test)]
mod tests;

use calibre_files_core::{BookFile, IoKind};
use serde::{Deserialize, Serialize};

pub use date::{Date, Days, Month, day};
pub use formats::{KOREADER_EXTENSIONS, koreader_takes};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    /// By its path.
    Folder(Box<str>),
    /// Above every folder, on Windows.
    Drives,
}

impl Place {
    /// ```
    /// # use calibre_files_frontend::Place;
    /// let above_folder = |path: &str| Place::Folder(path.into()).above();
    /// # #[cfg(unix)] {
    /// assert_eq!(above_folder("/books/Novels"), Some(Place::Folder("/books".into())));
    /// assert_eq!(above_folder("/"), None);
    /// # }
    /// # #[cfg(windows)] {
    /// assert_eq!(above_folder(r"C:\books"), Some(Place::Folder(r"C:\".into())));
    /// assert_eq!(above_folder(r"C:\"), Some(Place::Drives));
    /// # }
    /// assert_eq!(Place::Drives.above(), None);
    /// ```
    #[must_use]
    pub fn above(&self) -> Option<Self> {
        use std::path::Path;

        let Self::Folder(path) = self else {
            return None;
        };
        Path::new(&**path)
            .parent()
            .map_or(cfg!(windows).then_some(Self::Drives), |parent| {
                parent.to_str().map(|parent| Self::Folder(parent.into()))
            })
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    /// By its path.
    Folder(Box<str>),
    Book {
        file: BookFile,
        bytes: u64,
        modified: Option<Modified>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modified {
    /// Milliseconds since 1970, or before it when negative.
    pub at: i64,
    /// By the user's own calendar.
    pub date: Option<Date>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// In any order.
    pub entries: Box<[Entry]>,
    /// Entries that can't be read, or have a name that the core can't send.
    pub left_out: usize,
    pub days: Option<Days>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PickInput {
    Action(PickAction),
    Read {
        place: Place,
        result: Result<Listing, IoKind>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PickAction {
    /// Towards the first row, by this many.
    Back(usize),
    Forward(usize),
    Tick,
    Open,
    Up,
    Enter,
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PickOutput {
    Read(Place),
    Chosen(Box<[BookFile]>),
    Quit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picking {
    pub place: Place,
    pub rows: Box<[Entry]>,
    pub highlighted: usize,
    pub ticked: Box<[BookFile]>,
    pub left_out: usize,
    pub days: Option<Days>,
    pub status: PickStatus,
}

/// The rows are those of [`Picking::place`] in each.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PickStatus {
    Ready,
    Reading(Place),
    Unreadable { place: Place, kind: IoKind },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enter<'picking> {
    Open,
    Send(&'picking [BookFile]),
}

impl Picking {
    #[must_use]
    pub fn current(&self) -> Option<&Entry> {
        self.rows.get(self.highlighted)
    }

    #[must_use]
    pub fn enter(&self) -> Option<Enter<'_>> {
        match (self.current(), &*self.ticked) {
            (Some(Entry::Folder(_)), _) => Some(Enter::Open),
            (Some(Entry::Book { file, .. }), []) => Some(Enter::Send(core::slice::from_ref(file))),
            (None, []) => None,
            (Some(Entry::Book { .. }) | None, ticked) => Some(Enter::Send(ticked)),
        }
    }

    #[must_use]
    pub fn is_reading(&self, place: &Place) -> bool {
        matches!(&self.status, PickStatus::Reading(reading) if reading == place)
    }

    /// ```
    /// # use calibre_files_core::IoKind;
    /// # use calibre_files_frontend::{PickStatus, Picker, Picking, Place};
    /// let (picker, _) = Picker::open(Place::Folder("/books".into()));
    /// let said = |status| Picking { status, ..picker.view().clone() }.said();
    /// let place = Place::Folder("/books/Nov\u{1b}[31mels".into());
    /// assert_eq!(said(PickStatus::Ready).as_deref(), Some("No folders or books here."));
    /// assert_eq!(said(PickStatus::Reading(place.clone())).as_deref(), Some("Reading Novels…"));
    /// assert_eq!(said(PickStatus::Reading(Place::Drives)).as_deref(), Some("Reading the drives…"));
    /// let unreadable = |kind| PickStatus::Unreadable { place: place.clone(), kind };
    /// assert_eq!(said(unreadable(IoKind::NotFound)).as_deref(), Some("Not found: Novels"));
    /// assert_eq!(
    ///     said(unreadable(IoKind::PermissionDenied)).as_deref(),
    ///     Some("Can't be read (PermissionDenied): Novels")
    /// );
    /// ```
    #[must_use]
    pub fn said(&self) -> Option<String> {
        match &self.status {
            PickStatus::Ready => self.rows.is_empty().then(|| match self.left_out {
                0 => "No folders or books here.".to_owned(),
                left_out => format!("No folders or books here; {left_out} can't be read."),
            }),
            PickStatus::Reading(Place::Drives) => Some("Reading the drives…".to_owned()),
            PickStatus::Reading(place) => {
                Some(format!("Reading {name}…", name = folder_name(place)))
            }
            PickStatus::Unreadable { place, kind } => {
                let name = folder_name(place);
                Some(match kind {
                    IoKind::NotFound => format!("Not found: {name}"),
                    kind => format!("Can't be read ({kind:?}): {name}"),
                })
            }
        }
    }
}

/// Only for showing: the folder may not be found by it.
///
/// ```
/// # use calibre_files_frontend::{Place, folder_name};
/// let shown = |path: &str| folder_name(&Place::Folder(path.into()));
/// assert_eq!(shown("/books/Nov\u{1b}[31mels"), "Novels");
/// assert_eq!(shown("/"), "/");
/// assert_eq!(folder_name(&Place::Drives), "Drives");
/// ```
#[must_use]
pub fn folder_name(place: &Place) -> String {
    use crate::notice::last_part;

    match place {
        Place::Folder(path) => last_part(path),
        Place::Drives => "Drives".to_owned(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picker {
    view: Picking,
    /// Whether going up asked for the last read.
    rising: bool,
}

type Step = (Picker, Option<PickOutput>);

impl Picker {
    #[must_use]
    pub fn open(start: Place) -> (Self, PickOutput) {
        (
            Self {
                view: Picking {
                    place: start.clone(),
                    rows: Box::new([]),
                    highlighted: 0,
                    ticked: Box::new([]),
                    left_out: 0,
                    days: None,
                    status: PickStatus::Reading(start.clone()),
                },
                rising: false,
            },
            PickOutput::Read(start),
        )
    }

    #[must_use]
    pub fn view(&self) -> &Picking {
        &self.view
    }

    #[must_use]
    pub fn step(self, input: PickInput) -> Step {
        match input {
            PickInput::Action(action) => self.acted(action),
            PickInput::Read { place, result } => {
                if self.view.is_reading(&place) {
                    (self.read(place, result), None)
                } else {
                    (self, None)
                }
            }
        }
    }

    fn acted(self, action: PickAction) -> Step {
        match action {
            PickAction::Back(rows) => {
                let row = self.view.highlighted.saturating_sub(rows);
                (self.highlighting(row), None)
            }
            PickAction::Forward(rows) => {
                let row = self.view.highlighted.saturating_add(rows);
                (self.highlighting(row), None)
            }
            PickAction::Tick => (self.ticked(), None),
            PickAction::Open => self.opened(),
            PickAction::Up => self.risen(),
            PickAction::Enter => self.entered(),
            PickAction::Quit => (self, Some(PickOutput::Quit)),
        }
    }

    fn highlighting(self, row: usize) -> Self {
        Self {
            view: Picking {
                highlighted: row.min(self.view.rows.len().saturating_sub(1)),
                ..self.view
            },
            ..self
        }
    }

    fn ticked(self) -> Self {
        let Some(Entry::Book { file, .. }) = self.view.current() else {
            return self;
        };
        let ticked = if self.view.ticked.contains(file) {
            self.view
                .ticked
                .iter()
                .filter(|&ticked| ticked != file)
                .cloned()
                .collect()
        } else {
            self.view.ticked.iter().chain([file]).cloned().collect()
        };
        Self {
            view: Picking {
                ticked,
                ..self.view
            },
            ..self
        }
    }

    fn opened(self) -> Step {
        match self.view.current() {
            Some(Entry::Folder(path)) => {
                let place = Place::Folder(path.clone());
                self.reading(place, false)
            }
            Some(Entry::Book { .. }) | None => (self, None),
        }
    }

    fn risen(self) -> Step {
        let next = match &self.view.status {
            PickStatus::Reading(place) if self.rising => place.above(),
            PickStatus::Unreadable { place, .. } if self.rising => {
                place.above().or_else(|| Some(place.clone()))
            }
            PickStatus::Ready | PickStatus::Reading(_) | PickStatus::Unreadable { .. } => {
                self.view.place.above()
            }
        };
        match next {
            Some(place) => self.reading(place, true),
            None => (self, None),
        }
    }

    fn entered(self) -> Step {
        match self.view.enter() {
            Some(Enter::Open) => self.opened(),
            Some(Enter::Send(books)) => {
                let chosen = PickOutput::Chosen(books.into());
                (self, Some(chosen))
            }
            None => (self, None),
        }
    }

    fn reading(self, place: Place, rising: bool) -> Step {
        if self.view.is_reading(&place) {
            (self, None)
        } else {
            (
                Self {
                    view: Picking {
                        status: PickStatus::Reading(place.clone()),
                        ..self.view
                    },
                    rising,
                },
                Some(PickOutput::Read(place)),
            )
        }
    }

    fn read(self, place: Place, result: Result<Listing, IoKind>) -> Self {
        Self {
            view: match result {
                Ok(Listing {
                    entries,
                    left_out,
                    days,
                }) => {
                    let rows = order::rows(entries);
                    Picking {
                        highlighted: order::row_towards(&self.view.place, &rows).unwrap_or(0),
                        place,
                        rows,
                        ticked: self.view.ticked,
                        left_out,
                        days,
                        status: PickStatus::Ready,
                    }
                }
                Err(kind) => Picking {
                    status: PickStatus::Unreadable { place, kind },
                    ..self.view
                },
            },
            ..self
        }
    }
}
