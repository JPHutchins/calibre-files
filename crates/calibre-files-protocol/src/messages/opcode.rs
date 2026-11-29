// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize};

/// calibre's smart-device opcode table; 10 is unassigned.
///
/// ```
/// use calibre_files_protocol::Opcode;
///
/// assert_eq!(u8::from(Opcode::Error), 20);
/// assert_eq!(Opcode::try_from(9), Ok(Opcode::GetInitializationInfo));
/// assert_eq!(Opcode::try_from(10), Err(10));
/// assert!((0..=u8::MAX).filter_map(|raw| Opcode::try_from(raw).ok()).all(|opcode| Opcode::try_from(u8::from(opcode)) == Ok(opcode)));
/// assert_eq!((0..=u8::MAX).filter(|&raw| Opcode::try_from(raw).is_ok()).count(), 22);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(into = "u8", try_from = "u8")]
#[repr(u8)]
pub enum Opcode {
    Ok = 0,
    SetCalibreDeviceInfo = 1,
    SetCalibreDeviceName = 2,
    GetDeviceInformation = 3,
    TotalSpace = 4,
    FreeSpace = 5,
    GetBookCount = 6,
    SendBooklists = 7,
    SendBook = 8,
    GetInitializationInfo = 9,
    BookDone = 11,
    Noop = 12,
    DeleteBook = 13,
    GetBookFileSegment = 14,
    GetBookMetadata = 15,
    SendBookMetadata = 16,
    DisplayMessage = 17,
    CalibreBusy = 18,
    SetLibraryInfo = 19,
    Error = 20,
    GetCollections = 21,
    UpdateCollections = 22,
}

impl Opcode {
    const ALL: [Self; 22] = [
        Self::Ok,
        Self::SetCalibreDeviceInfo,
        Self::SetCalibreDeviceName,
        Self::GetDeviceInformation,
        Self::TotalSpace,
        Self::FreeSpace,
        Self::GetBookCount,
        Self::SendBooklists,
        Self::SendBook,
        Self::GetInitializationInfo,
        Self::BookDone,
        Self::Noop,
        Self::DeleteBook,
        Self::GetBookFileSegment,
        Self::GetBookMetadata,
        Self::SendBookMetadata,
        Self::DisplayMessage,
        Self::CalibreBusy,
        Self::SetLibraryInfo,
        Self::Error,
        Self::GetCollections,
        Self::UpdateCollections,
    ];
}

impl From<Opcode> for u8 {
    fn from(opcode: Opcode) -> Self {
        opcode as u8
    }
}

impl TryFrom<u8> for Opcode {
    type Error = u8;

    fn try_from(raw: u8) -> Result<Self, u8> {
        Self::ALL
            .into_iter()
            .find(|&opcode| u8::from(opcode) == raw)
            .ok_or(raw)
    }
}

impl core::fmt::Display for Opcode {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self, formatter)
    }
}
