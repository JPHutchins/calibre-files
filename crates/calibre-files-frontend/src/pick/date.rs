// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Date {
    pub year: u16,
    pub month: Month,
    pub day: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Month {
    January,
    February,
    March,
    April,
    May,
    June,
    July,
    August,
    September,
    October,
    November,
    December,
}

/// When a folder was read, by the user's own calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Days {
    pub today: Date,
    pub yesterday: Date,
}

/// ```
/// # use calibre_files_frontend::{Date, Days, Month, day};
/// let of = |year, month, day| Date { year, month, day };
/// let days = Days { today: of(2026, Month::January, 1), yesterday: of(2025, Month::December, 31) };
/// assert_eq!(day(of(2026, Month::January, 1), days), "today");
/// assert_eq!(day(of(2025, Month::December, 31), days), "yesterday");
/// assert_eq!(day(of(2026, Month::January, 2), days), "2 Jan");
/// assert_eq!(day(of(2025, Month::December, 30), days), "Dec 2025");
/// assert_eq!(day(of(2025, Month::January, 1), days), "Jan 2025");
/// assert_eq!(day(of(2027, Month::January, 1), days), "Jan 2027");
/// ```
#[must_use]
pub fn day(date: Date, days: Days) -> String {
    let Date { year, month, day } = date;
    let month = month.short();
    if date == days.today {
        "today".to_owned()
    } else if date == days.yesterday {
        "yesterday".to_owned()
    } else if year == days.today.year {
        format!("{day} {month}")
    } else {
        format!("{month} {year}")
    }
}

impl Month {
    const fn short(self) -> &'static str {
        match self {
            Self::January => "Jan",
            Self::February => "Feb",
            Self::March => "Mar",
            Self::April => "Apr",
            Self::May => "May",
            Self::June => "Jun",
            Self::July => "Jul",
            Self::August => "Aug",
            Self::September => "Sep",
            Self::October => "Oct",
            Self::November => "Nov",
            Self::December => "Dec",
        }
    }
}
