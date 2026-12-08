//! HTTP dates, in the one form a sender generates: `Sun, 06 Nov 1994 08:49:37 GMT` (D62).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

const SECONDS_PER_DAY: i64 = 86_400;

/// The time an IMF-fixdate names (RFC 9110 Section 5.6.7), or `None` for anything else, the
/// two obsolete forms included.
///
/// Every field has a fixed width and the names are case-sensitive. The day name is checked
/// to be one, not to be the right one. A leap second, `23:59:60`, is the second after.
pub(crate) fn parse(text: &str) -> Option<SystemTime> {
    let mut rest = text;
    let name = field(&mut rest, 3, ", ")?;
    let day = number(field(&mut rest, 2, " ")?)?;
    let month = field(&mut rest, 3, " ")?;
    let year = number(field(&mut rest, 4, " ")?)?;
    let hour = number(field(&mut rest, 2, ":")?)?;
    let minute = number(field(&mut rest, 2, ":")?)?;
    let second = number(field(&mut rest, 2, " GMT")?)?;

    let month = (1..)
        .zip(MONTHS)
        .find_map(|(number, known)| (known == month).then_some(number))?;

    let valid = rest.is_empty()
        && DAY_NAMES.contains(&name)
        && (1..=days_in_month(year, month)).contains(&day)
        && hour < 24
        && minute < 60
        && second <= 60;

    if !valid {
        return None;
    }

    let seconds =
        days_since_epoch(year, month, day) * SECONDS_PER_DAY + hour * 3_600 + minute * 60 + second;

    match u64::try_from(seconds) {
        Ok(after) => UNIX_EPOCH.checked_add(Duration::from_secs(after)),
        Err(_) => UNIX_EPOCH.checked_sub(Duration::from_secs(seconds.unsigned_abs())),
    }
}

/// Takes the next `width` bytes of `rest`, which the `separator` must follow.
fn field<'a>(rest: &mut &'a str, width: usize, separator: &str) -> Option<&'a str> {
    let (field, after) = rest.split_at_checked(width)?;
    *rest = after.strip_prefix(separator)?;
    Some(field)
}

/// A field of decimal digits. `str::parse` alone would also take a sign.
fn number(field: &str) -> Option<i64> {
    if !field.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    field.parse().ok()
}

fn days_in_month(year: i64, month: i64) -> i64 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days from 1970-01-01 to a date of the Gregorian calendar. The year is counted from March,
/// so that the leap day falls at its end, in cycles of 400 years, which all have 146097 days.
fn days_since_epoch(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let (cycle, year_of_cycle) = (year.div_euclid(400), year.rem_euclid(400));
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_cycle = year_of_cycle * 365 + year_of_cycle / 4 - year_of_cycle / 100 + day_of_year;

    // 719468 days lie between 0000-03-01, where a cycle starts, and 1970-01-01.
    cycle * 146_097 + day_of_cycle - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(text: &str) -> Option<i64> {
        let time = parse(text)?;
        Some(match time.duration_since(UNIX_EPOCH) {
            Ok(after) => after.as_secs() as i64,
            Err(before) => -(before.duration().as_secs() as i64),
        })
    }

    #[test]
    fn an_imf_fixdate_is_the_time_it_names() {
        assert_eq!(seconds("Sun, 06 Nov 1994 08:49:37 GMT"), Some(784_111_777));
        assert_eq!(seconds("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
        assert_eq!(seconds("Wed, 31 Dec 1969 23:59:59 GMT"), Some(-1));
        assert_eq!(
            seconds("Wed, 21 Oct 2037 07:28:00 GMT"),
            Some(2_139_722_880)
        );
        assert_eq!(
            seconds("Fri, 31 Dec 9999 23:59:59 GMT"),
            Some(253_402_300_799)
        );
    }

    #[test]
    fn leap_days_follow_the_gregorian_calendar() {
        assert!(parse("Thu, 29 Feb 2024 12:00:00 GMT").is_some());
        assert!(parse("Tue, 29 Feb 2000 12:00:00 GMT").is_some());
        assert!(parse("Wed, 29 Feb 2023 12:00:00 GMT").is_none());
        assert!(parse("Thu, 29 Feb 1900 12:00:00 GMT").is_none());
        assert!(parse("Thu, 31 Apr 2025 12:00:00 GMT").is_none());
        assert_eq!(
            seconds("Fri, 01 Mar 2024 00:00:00 GMT"),
            seconds("Thu, 29 Feb 2024 00:00:00 GMT").map(|time| time + 86_400)
        );
    }

    #[test]
    fn a_leap_second_is_the_second_after() {
        assert_eq!(
            seconds("Sat, 31 Dec 2016 23:59:60 GMT"),
            seconds("Sun, 01 Jan 2017 00:00:00 GMT")
        );
        assert_eq!(
            seconds("Sun, 01 Jan 2017 00:00:00 GMT"),
            Some(1_483_228_800)
        );
    }

    #[test]
    fn the_day_name_is_one_but_need_not_be_the_right_one() {
        assert!(parse("Mon, 06 Nov 1994 08:49:37 GMT").is_some());
        assert!(parse("Xyz, 06 Nov 1994 08:49:37 GMT").is_none());
    }

    #[test]
    fn anything_else_is_not_a_date() {
        for text in [
            // The obsolete forms, RFC 850 and asctime.
            "Sunday, 06-Nov-94 08:49:37 GMT",
            "Sun Nov  6 08:49:37 1994",
            // Names in another case, another zone, a field of another width.
            "sun, 06 Nov 1994 08:49:37 GMT",
            "Sun, 06 nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 08:49:37 gmt",
            "Sun, 06 Nov 1994 08:49:37 UTC",
            "Sun, 06 Nov 1994 08:49:37 +0000",
            "Sun, 6 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 94 08:49:37 GMT",
            "Sun, 06 Nov 1994 8:49:37 GMT",
            // A field out of range, or with a sign.
            "Sun, 00 Nov 1994 08:49:37 GMT",
            "Sun, 31 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 24:00:00 GMT",
            "Sun, 06 Nov 1994 08:60:00 GMT",
            "Sun, 06 Nov 1994 08:49:61 GMT",
            "Sun, +6 Nov 1994 08:49:37 GMT",
            // Too short, too long, empty, or not ASCII where a field should be.
            "Sun, 06 Nov 1994 08:49:37",
            "Sun, 06 Nov 1994 08:49:37 GMT ",
            " Sun, 06 Nov 1994 08:49:37 GMT",
            "",
            "Sun, 06 N\u{f6}v 1994 08:49:37 GMT",
            "Su\u{f6}, 06 Nov 1994 08:49:37 GMT",
        ] {
            assert_eq!(parse(text), None, "{text:?}");
        }
    }
}
