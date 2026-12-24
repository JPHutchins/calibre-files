// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize, Serializer};

/// Besides the lpath and size the `SEND_BOOK` already carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WireMetadata {
    pub uuid: BookUuid,
    pub title: WireText,
    pub authors: Authors,
    pub author_sort: WireText,
    pub last_modified: Timestamp,
    pub series: Option<Series>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    pub name: WireText,
    pub index: SeriesIndex,
}

/// ```
/// use calibre_files_protocol::SeriesIndex;
///
/// assert_eq!(serde_json::to_string(&SeriesIndex::new(2.5).unwrap()).unwrap(), "2.5");
/// assert_eq!(serde_json::to_string(&SeriesIndex::new(1.0).unwrap()).unwrap(), "1.0");
/// assert!(SeriesIndex::new(0.0).is_some());
/// assert!(SeriesIndex::new(SeriesIndex::MAX).is_some());
/// assert!(SeriesIndex::new(-0.5).is_none());
/// assert!(SeriesIndex::new(SeriesIndex::MAX * 2.0).is_none());
/// assert!(SeriesIndex::new(f64::NAN).is_none());
/// assert!(SeriesIndex::new(f64::INFINITY).is_none());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(transparent)]
pub struct SeriesIndex(f64);

/// ```
/// use calibre_files_protocol::{WireText, WireTextError};
///
/// assert!(WireText::new("Hobbit, The").is_ok());
/// assert_eq!(WireText::new("a\nb"), Err(WireTextError::ControlCharacter { offset: 1 }));
/// assert!(WireText::new(&"x".repeat(WireText::MAX_CHARS)).is_ok());
/// assert_eq!(
///     WireText::new(&"x".repeat(WireText::MAX_CHARS + 1)),
///     Err(WireTextError::TooLong { chars: WireText::MAX_CHARS + 1 }),
/// );
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct WireText(Box<str>);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum WireTextError {
    TooLong { chars: usize },
    ControlCharacter { offset: usize },
}

/// ```
/// use calibre_files_protocol::{Authors, WireText};
///
/// let ada = WireText::new("Ada Author").unwrap();
/// assert!(Authors::new(Box::new([])).is_none());
/// assert!(Authors::new(vec![ada.clone(); Authors::MAX].into()).is_some());
/// assert!(Authors::new(vec![ada; Authors::MAX + 1].into()).is_none());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Authors(Box<[WireText]>);

/// In calibre's hyphenated lowercase form.
///
/// ```
/// use calibre_files_protocol::BookUuid;
///
/// let uuid = BookUuid::from_bytes(*b"\x6f\x0c\x1b\x9e\x6a\x51\x4c\x8e\x9a\x51\x00\x00\x00\x00\x00\xd5");
/// assert_eq!(serde_json::to_string(&uuid).unwrap(), r#""6f0c1b9e-6a51-4c8e-9a51-0000000000d5""#);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BookUuid([u8; 16]);

/// UTC, in calibre's `last_modified` form.
///
/// ```
/// use calibre_files_protocol::Timestamp;
///
/// let shown = |seconds| Timestamp::from_unix_seconds(seconds).map(|time| time.as_str().to_owned());
/// assert_eq!(shown(0).as_deref(), Some("1970-01-01T00:00:00+00:00"));
/// assert_eq!(shown(1_767_225_600).as_deref(), Some("2026-01-01T00:00:00+00:00"));
/// assert_eq!(shown(951_868_799).as_deref(), Some("2000-02-29T23:59:59+00:00"));
/// assert_eq!(shown(-62_167_219_200).as_deref(), Some("0000-01-01T00:00:00+00:00"));
/// assert_eq!(shown(253_402_300_799).as_deref(), Some("9999-12-31T23:59:59+00:00"));
/// assert_eq!(shown(-62_167_219_201), None);
/// assert_eq!(shown(253_402_300_800), None);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(transparent)]
pub struct Timestamp(Box<str>);

/// In bytes, no more than a Lua number holds exactly.
///
/// ```
/// use calibre_files_protocol::BookLength;
///
/// assert_eq!(BookLength::MAX, (1 << 53) - 1);
/// assert!(BookLength::new(BookLength::MAX).is_some());
/// assert!(BookLength::new(BookLength::MAX + 1).is_none());
/// let refused = serde_json::from_str::<BookLength>(&(BookLength::MAX + 1).to_string());
/// assert!(refused.unwrap_err().to_string().contains("more than a Lua number holds"));
/// assert_eq!(serde_json::to_string(&BookLength::new(7).unwrap()).unwrap(), "7");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "u64", into = "u64")]
pub struct BookLength(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BookTooLarge {
    pub bytes: u64,
}

impl WireText {
    pub const MAX_CHARS: usize = 1024;

    /// # Errors
    ///
    /// When `text` has a control character or more than [`WireText::MAX_CHARS`] chars.
    pub fn new(text: &str) -> Result<Self, WireTextError> {
        text.chars()
            .position(char::is_control)
            .map_or(Ok(()), |offset| {
                Err(WireTextError::ControlCharacter { offset })
            })?;
        match text.chars().count() {
            chars if chars > Self::MAX_CHARS => Err(WireTextError::TooLong { chars }),
            _ => Ok(Self(text.into())),
        }
    }
}

impl Authors {
    pub const MAX: usize = 64;

    #[must_use]
    pub fn new(names: Box<[WireText]>) -> Option<Self> {
        (1..=Self::MAX)
            .contains(&names.len())
            .then_some(Self(names))
    }
}

impl BookUuid {
    #[must_use]
    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// Only in the form in which it is sent: the reader lists what it was sent.
    pub(crate) fn listed(text: &str) -> Option<Self> {
        u128::from_str_radix(&text.replace('-', ""), 16)
            .map(|uuid| Self(uuid.to_be_bytes()))
            .ok()
            .filter(|uuid| uuid.to_string() == text)
    }
}

impl core::fmt::Display for BookUuid {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0
            .iter()
            .enumerate()
            .try_for_each(|(index, byte)| match index {
                4 | 6 | 8 | 10 => write!(formatter, "-{byte:02x}"),
                _ => write!(formatter, "{byte:02x}"),
            })
    }
}

impl Serialize for BookUuid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl Timestamp {
    const EARLIEST: i64 = -62_167_219_200;
    const LATEST: i64 = 253_402_300_799;
    const SECONDS_PER_DAY: i64 = 86_400;
    const DAYS_FROM_YEAR_ZERO_TO_EPOCH: i64 = 719_468;
    const DAYS_PER_ERA: i64 = 146_097;

    #[must_use]
    pub fn from_unix_seconds(seconds: i64) -> Option<Self> {
        (Self::EARLIEST..=Self::LATEST)
            .contains(&seconds)
            .then(|| Self::format(seconds))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn format(seconds: i64) -> Self {
        let (year, month, day) = Self::civil(
            seconds
                .div_euclid(Self::SECONDS_PER_DAY)
                .saturating_add(Self::DAYS_FROM_YEAR_ZERO_TO_EPOCH),
        );
        let of_day = seconds.rem_euclid(Self::SECONDS_PER_DAY);
        Self(
            format!(
                "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}+00:00",
                hour = of_day.div_euclid(3600),
                minute = of_day.rem_euclid(3600).div_euclid(60),
                second = of_day.rem_euclid(60),
            )
            .into(),
        )
    }

    /// Howard Hinnant's `civil_from_days`, counting days from 0000-03-01.
    fn civil(days: i64) -> (i64, i64, i64) {
        let day_of_era = days.rem_euclid(Self::DAYS_PER_ERA);
        let year_of_era = day_of_era
            .saturating_sub(day_of_era.div_euclid(1460))
            .saturating_add(day_of_era.div_euclid(36_524))
            .saturating_sub(day_of_era.div_euclid(146_096))
            .div_euclid(365);
        let day_of_year = day_of_era.saturating_sub(
            year_of_era
                .saturating_mul(365)
                .saturating_add(year_of_era.div_euclid(4))
                .saturating_sub(year_of_era.div_euclid(100)),
        );
        let shifted_month = day_of_year
            .saturating_mul(5)
            .saturating_add(2)
            .div_euclid(153);
        let month = match shifted_month {
            0..=9 => shifted_month.saturating_add(3),
            _ => shifted_month.saturating_sub(9),
        };
        (
            year_of_era
                .saturating_add(days.div_euclid(Self::DAYS_PER_ERA).saturating_mul(400))
                .saturating_add(i64::from(month <= 2)),
            month,
            day_of_year
                .saturating_sub(
                    shifted_month
                        .saturating_mul(153)
                        .saturating_add(2)
                        .div_euclid(5),
                )
                .saturating_add(1),
        )
    }
}

impl SeriesIndex {
    pub const MAX: f64 = 1_000_000.0;

    #[must_use]
    pub fn new(index: f64) -> Option<Self> {
        (index.is_finite() && (0.0..=Self::MAX).contains(&index)).then_some(Self(index))
    }
}

/// Never NaN, so equality is reflexive.
impl Eq for SeriesIndex {}

impl BookLength {
    pub const MAX: u64 = 9_007_199_254_740_991;

    #[must_use]
    pub fn new(bytes: u64) -> Option<Self> {
        (bytes <= Self::MAX).then_some(Self(bytes))
    }

    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for BookLength {
    type Error = BookTooLarge;

    fn try_from(bytes: u64) -> Result<Self, Self::Error> {
        Self::new(bytes).ok_or(BookTooLarge { bytes })
    }
}

impl From<BookLength> for u64 {
    fn from(length: BookLength) -> Self {
        length.0
    }
}

impl core::fmt::Display for BookTooLarge {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(
            formatter,
            "{bytes} bytes is more than a Lua number holds exactly",
            bytes = self.bytes
        )
    }
}
