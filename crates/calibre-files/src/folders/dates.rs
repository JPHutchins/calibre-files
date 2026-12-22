// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

use std::time::SystemTime;

use calibre_files_frontend::{Date, Days, Modified};
use jiff::tz::TimeZone;
use jiff::{Timestamp, civil};

pub(super) fn modified(time: SystemTime, zone: &TimeZone) -> Option<Modified> {
    milliseconds(time).map(|at| Modified {
        at,
        date: local(at, zone),
    })
}

pub(super) fn days(zone: &TimeZone) -> Option<Days> {
    let today = zone.to_datetime(Timestamp::now()).date();
    Some(Days {
        today: shown(today)?,
        yesterday: shown(today.yesterday().ok()?)?,
    })
}

fn milliseconds(time: SystemTime) -> Option<i64> {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).ok(),
        Err(before) => i64::try_from(before.duration().as_millis())
            .ok()?
            .checked_neg(),
    }
}

fn local(at: i64, zone: &TimeZone) -> Option<Date> {
    shown(
        zone.to_datetime(Timestamp::from_millisecond(at).ok()?)
            .date(),
    )
}

fn shown(date: civil::Date) -> Option<Date> {
    use calibre_files_frontend::Month;

    Some(Date {
        year: u16::try_from(date.year()).ok().filter(|year| *year > 0)?,
        month: match date.month() {
            1 => Month::January,
            2 => Month::February,
            3 => Month::March,
            4 => Month::April,
            5 => Month::May,
            6 => Month::June,
            7 => Month::July,
            8 => Month::August,
            9 => Month::September,
            10 => Month::October,
            11 => Month::November,
            12 => Month::December,
            _ => return None,
        },
        day: u8::try_from(date.day()).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use core::time::Duration;
    use std::time::SystemTime;

    use calibre_files_frontend::{Date, Month};
    use jiff::Timestamp;
    use jiff::tz::{self, TimeZone};
    use rstest::rstest;

    use super::{local, milliseconds};

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    fn east(hours: i8) -> TimeZone {
        TimeZone::fixed(tz::offset(hours))
    }

    #[rstest]
    #[case::behind("2026-12-12T00:30:00Z", -1, 11)]
    #[case::level("2026-12-12T00:30:00Z", 0, 12)]
    #[case::ahead("2026-12-12T23:30:00Z", 1, 13)]
    fn a_day_is_the_users_own(#[case] time: &str, #[case] hours: i8, #[case] day: u8) {
        assert_eq!(
            local(at(time), &east(hours)),
            Some(Date {
                year: 2026,
                month: Month::December,
                day
            })
        );
    }

    #[test]
    fn a_date_outside_the_years_1_to_9999_is_left_out() {
        let year = |time: &str| local(at(time), &TimeZone::UTC).map(|date| date.year);
        assert_eq!(year("0000-12-31T23:59:59Z"), None);
        assert_eq!(year("0001-01-01T00:00:00Z"), Some(1));
        assert_eq!(year("9999-12-30T00:00:00Z"), Some(9999));
        for hours in [-25, 25] {
            for extreme in [i64::MIN, Timestamp::MIN.as_millisecond(), i64::MAX] {
                assert_eq!(local(extreme, &east(hours)), None, "{extreme}");
            }
            assert!(local(Timestamp::MAX.as_millisecond(), &east(hours)).is_some());
        }
    }

    #[test]
    fn a_time_before_1970_counts_backwards() {
        let time = SystemTime::UNIX_EPOCH
            .checked_sub(Duration::from_millis(1500))
            .unwrap();
        assert_eq!(milliseconds(time), Some(-1500));
    }
}
