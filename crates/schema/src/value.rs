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

pub fn is_valid_date(input: &str) -> bool {
    if input.len() != 10 || !input.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let Ok(format) = format_description::parse_borrowed::<2>(DATE_FORMAT) else {
        return false;
    };
    Date::parse(input, &format).is_ok()
}

pub(crate) fn is_valid_email(input: &str) -> bool {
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

pub fn normalise_datetime(input: &str) -> Option<String> {
    OffsetDateTime::parse(input, &Rfc3339)
        .ok()?
        .checked_to_offset(UtcOffset::UTC)?
        .format(&Rfc3339)
        .ok()
}

pub fn datetime_to_input(input: &str) -> Option<String> {
    let mut datetime = normalise_datetime(input)?;
    datetime.pop();
    Some(datetime)
}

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
