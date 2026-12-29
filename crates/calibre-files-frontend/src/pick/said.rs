// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use calibre_files_core::IoKind;

use super::{PickStatus, Picking, Place};

impl Picking {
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
