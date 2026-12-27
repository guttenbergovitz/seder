//! Value parsing, normalisation and validation helpers for dates, datetimes, emails, URLs and slugs.

use jiff::{
    civil,
    tz::{AmbiguousOffset, TimeZone},
    Timestamp,
};
use time::{
    format_description::{self, well_known::Rfc3339},
    Date, OffsetDateTime, PrimitiveDateTime, UtcOffset,
};
use url::{Host, Url};

const DATE_FORMAT: &str = "[year]-[month]-[day]";
const DATETIME_INPUT_FORMAT: &str = "[year]-[month]-[day]T[hour]:[minute]:[second]";
const DATETIME_INPUT_MINUTES_FORMAT: &str = "[year]-[month]-[day]T[hour]:[minute]";
const DATETIME_INPUT_FRACTION_FORMAT: &str =
    "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond]";

/// Civil UTC date and time for Unix seconds: year, month, day, hour, minute
/// and second.
#[must_use]
pub fn utc_from_unix(seconds: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    // Howard Hinnant's days-to-civil algorithm.
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    // Every component is bounded by the arithmetic above.
    let small = |value: i64| u32::try_from(value).unwrap_or_default();
    (
        year,
        small(month),
        small(day),
        small(seconds_of_day / 3_600),
        small(seconds_of_day % 3_600 / 60),
        small(seconds_of_day % 60),
    )
}

/// Formats a stored Unix-seconds timestamp as RFC 3339 in UTC.
#[must_use]
pub fn rfc3339_from_unix(value: &str) -> Option<String> {
    let (year, month, day, hour, minute, second) = utc_from_unix(value.parse().ok()?);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
    ))
}

/// Converts arbitrary text into a lowercase ASCII hyphen-separated slug.
#[must_use]
pub fn slugify(input: &str) -> String {
    let transliterated = deunicode::deunicode(input);
    let mut slug = String::with_capacity(transliterated.len());
    for character in transliterated.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    if slug.ends_with('-') {
        slug.pop();
    }
    slug
}

/// Returns whether `input` is a valid ISO 8601 calendar date (`YYYY-MM-DD`).
#[must_use]
pub fn is_valid_date(input: &str) -> bool {
    if input.len() != 10 || !input.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let Ok(format) = format_description::parse_borrowed::<2>(DATE_FORMAT) else {
        return false;
    };
    Date::parse(input, &format).is_ok()
}

/// Returns whether `input` is a valid date written to `precision`.
#[must_use]
pub fn is_valid_date_to(input: &str, precision: crate::DatePrecision) -> bool {
    let rest = match precision {
        crate::DatePrecision::Day => "",
        crate::DatePrecision::Month => "-01",
        crate::DatePrecision::Year => "-01-01",
    };
    input.len() == precision.format().len() && is_valid_date(&format!("{input}{rest}"))
}

/// Returns whether `name` is a time zone of the compiled-in database, such as `Europe/Warsaw`.
#[must_use]
pub fn is_time_zone(name: &str) -> bool {
    TimeZone::get(name).is_ok()
}

/// Converts a `datetime-local` value in `zone` into a canonical UTC RFC 3339 string. A value
/// with its own offset is taken as written. A time skipped by a clock change is refused, and a
/// time that happens twice means the earlier instant.
#[must_use]
pub fn datetime_from_zone_input(input: &str, zone: &str) -> Option<String> {
    if let Some(exact) = normalise_datetime(input) {
        return Some(exact);
    }
    // The input format is checked as for UTC; the result then reads as a local time.
    let local: civil::DateTime = datetime_from_input(input)?
        .trim_end_matches('Z')
        .parse()
        .ok()?;
    let instant = TimeZone::get(zone).ok()?.to_ambiguous_timestamp(local);
    if matches!(instant.offset(), AmbiguousOffset::Gap { .. }) {
        return None;
    }
    normalise_datetime(&instant.earlier().ok()?.to_string())
}

/// Converts an RFC 3339 timestamp into a `datetime-local` value in `zone`. Returns `None` when
/// that local time would not read back as the same instant, as in the second pass through a
/// repeated hour.
#[must_use]
pub fn datetime_to_zone_input(input: &str, zone: &str) -> Option<String> {
    let canonical = normalise_datetime(input)?;
    let instant: Timestamp = canonical.parse().ok()?;
    let local = TimeZone::get(zone).ok()?.to_datetime(instant).to_string();
    (datetime_from_zone_input(&local, zone)? == canonical).then_some(local)
}

/// Returns whether `input` is a syntactically valid email address.
#[must_use]
pub fn is_valid_email(input: &str) -> bool {
    let Some((local, domain)) = input.split_once('@') else {
        return false;
    };
    if local.len() > 64
        || !local.split('.').all(|atom| {
            !atom.is_empty()
                && atom.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_\x60{|}~".contains(&byte)
                })
        })
        || has_space_or_control(domain)
        || domain
            .bytes()
            .any(|byte| byte.is_ascii() && !byte.is_ascii_alphanumeric() && !b".-".contains(&byte))
    {
        return false;
    }

    let Ok(Host::Domain(domain)) = Host::parse(domain) else {
        return false;
    };
    local.len() + 1 + domain.len() <= 254
        && domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Returns whether `input` is a valid HTTP or HTTPS web URL with a host.
#[must_use]
pub fn is_valid_web_url(input: &str) -> bool {
    let Some((scheme, remainder)) = input.split_once("://") else {
        return false;
    };
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || authority.is_empty()
        || has_space_or_control(input)
        || input.contains('\\')
        || input.split('%').skip(1).any(|escape| {
            !escape
                .as_bytes()
                .get(..2)
                .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
        })
    {
        return false;
    }
    Url::parse(input).is_ok_and(|url| url.has_host())
}

fn has_space_or_control(input: &str) -> bool {
    input
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
}

/// Parses an RFC 3339 timestamp and formats it in canonical UTC (`Z`).
#[must_use]
pub fn normalise_datetime(input: &str) -> Option<String> {
    OffsetDateTime::parse(input, &Rfc3339)
        .ok()?
        .checked_to_offset(UtcOffset::UTC)?
        .format(&Rfc3339)
        .ok()
}

/// Parses an RFC 3339 timestamp into Unix seconds.
#[must_use]
pub fn unix_from_datetime(input: &str) -> Option<i64> {
    Some(
        OffsetDateTime::parse(input, &Rfc3339)
            .ok()?
            .unix_timestamp(),
    )
}

/// Converts an RFC 3339 timestamp into a UTC `datetime-local` input value without the trailing `Z`.
#[must_use]
pub fn datetime_to_input(input: &str) -> Option<String> {
    let mut datetime = normalise_datetime(input)?;
    datetime.pop();
    Some(datetime)
}

/// Parses a UTC `datetime-local` HTML input value into a canonical RFC 3339 string.
#[must_use]
pub fn datetime_from_input(input: &str) -> Option<String> {
    let format = match input.len() {
        16 => DATETIME_INPUT_MINUTES_FORMAT,
        19 => DATETIME_INPUT_FORMAT,
        21..=29 => DATETIME_INPUT_FRACTION_FORMAT,
        _ => return None,
    };
    let format = format_description::parse_borrowed::<2>(format).ok()?;
    let datetime = PrimitiveDateTime::parse(input, &format).ok()?;
    datetime.assume_utc().format(&Rfc3339).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datetime_values_follow_the_clock_changes_of_a_zone() {
        let zone = "Europe/Warsaw";
        let from = |local| datetime_from_zone_input(local, zone);
        let to = |utc| datetime_to_zone_input(utc, zone);
        // Winter is UTC+1, summer UTC+2.
        assert_eq!(
            from("2027-01-10T18:00").as_deref(),
            Some("2027-01-10T17:00:00Z")
        );
        assert_eq!(
            from("2027-07-10T18:00:00").as_deref(),
            Some("2027-07-10T16:00:00Z")
        );
        assert_eq!(
            to("2027-07-10T16:00:00Z").as_deref(),
            Some("2027-07-10T18:00:00")
        );
        // 02:30 does not exist on 28 March and happens twice on 31 October 2027.
        assert_eq!(from("2027-03-28T02:30"), None);
        assert_eq!(
            from("2027-10-31T02:30").as_deref(),
            Some("2027-10-31T00:30:00Z")
        );
        assert_eq!(
            to("2027-10-31T00:30:00Z").as_deref(),
            Some("2027-10-31T02:30:00")
        );
        // The second 02:30 cannot be written as a local time; its offset form survives.
        assert_eq!(to("2027-10-31T01:30:00Z"), None);
        assert_eq!(
            from("2027-10-31T01:30:00Z").as_deref(),
            Some("2027-10-31T01:30:00Z")
        );
        assert!(is_time_zone(zone) && !is_time_zone("Europe/Atlantis"));
    }

    #[test]
    fn datetime_values_convert_between_rfc3339_and_utc_form_controls() {
        assert_eq!(
            normalise_datetime("2026-12-13T12:15:30+02:00").as_deref(),
            Some("2026-12-13T10:15:30Z")
        );
        assert_eq!(
            datetime_to_input("2026-12-13T12:15:30+02:00").as_deref(),
            Some("2026-12-13T10:15:30")
        );
        assert_eq!(
            datetime_from_input("2026-12-13T10:15:30").as_deref(),
            Some("2026-12-13T10:15:30Z")
        );
        assert_eq!(
            datetime_from_input("2026-12-13T10:15").as_deref(),
            Some("2026-12-13T10:15:00Z")
        );
        assert!(normalise_datetime("2026-02-30T10:15:30Z").is_none());
        assert!(normalise_datetime("9999-12-31T23:59:59-01:00").is_none());
        assert_eq!(
            datetime_to_input("2026-12-13T12:15:30.123456789+02:00").as_deref(),
            Some("2026-12-13T10:15:30.123456789")
        );
        assert_eq!(
            datetime_from_input("2026-12-13T10:15:30.123456789").as_deref(),
            Some("2026-12-13T10:15:30.123456789Z")
        );
    }
}

#[cfg(test)]
mod unix_time_tests {
    #[test]
    fn formats_unix_seconds_as_rfc3339() {
        assert_eq!(
            super::rfc3339_from_unix("0").as_deref(),
            Some("1970-01-01T00:00:00Z")
        );
        assert_eq!(
            super::rfc3339_from_unix("951782400").as_deref(),
            Some("2000-02-29T00:00:00Z")
        );
        assert_eq!(
            super::rfc3339_from_unix("1784793293").as_deref(),
            Some("2026-07-23T07:54:53Z")
        );
        assert_eq!(
            super::rfc3339_from_unix("-1").as_deref(),
            Some("1969-12-31T23:59:59Z")
        );
        assert_eq!(super::rfc3339_from_unix("soon"), None);
    }
}
