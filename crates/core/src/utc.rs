//! UTC date and timestamp parsing and formatting on `time`.

use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime};

pub(crate) fn today() -> Date {
    from_secs(crate::os::now())
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
        .date()
}

pub(crate) fn from_secs(secs: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp(secs).ok()
}

pub(crate) fn from_millis(ms: i64) -> Option<OffsetDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
}

pub(crate) fn parse_date(s: &str) -> Option<Date> {
    let b = s.as_bytes();
    if b.len() != 10
        || b[4] != b'-'
        || b[7] != b'-'
        || !b[0..4].iter().all(u8::is_ascii_digit)
        || !b[5..7].iter().all(u8::is_ascii_digit)
        || !b[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year: i32 = s[0..4].parse().ok()?;
    let month: u8 = s[5..7].parse().ok()?;
    let day: u8 = s[8..10].parse().ok()?;
    Date::from_calendar_date(year, Month::try_from(month).ok()?, day).ok()
}

pub(crate) fn rfc3339_ms(s: &str) -> Option<i64> {
    let dt = OffsetDateTime::parse(s, &Rfc3339).ok()?;
    i64::try_from(dt.unix_timestamp_nanos().div_euclid(1_000_000)).ok()
}

pub(crate) fn format_date(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

pub(crate) fn format_hms(secs: i64) -> String {
    let dt = from_secs(secs).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    format!("{:02}:{:02}:{:02}", dt.hour(), dt.minute(), dt.second())
}

pub(crate) fn format_utc(dt: OffsetDateTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
    )
}

fn stamp(year: i32, month: i32, day: i32, hour: i32, min: i32) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month = MONTHS[month.clamp(0, 11) as usize];
    let (h12, pm) = ((hour + 11) % 12 + 1, hour >= 12);
    let ampm = if pm { "PM" } else { "AM" };
    format!("{month} {day}, {year}, {h12}:{min:02} {ampm}")
}

/// Unix seconds as local "Nov 4, 2026, 3:05 PM".
pub fn when(t: i64) -> String {
    let tm = crate::os::local(t);
    stamp(
        tm.tm_year + 1900,
        tm.tm_mon,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
    )
}

/// Unix seconds as local "3:05 PM", with the date when it is not today's.
pub fn at(t: i64, now: i64) -> String {
    let said = when(t);
    let today = when(now);
    match (said.rsplit_once(", "), today.rsplit_once(", ")) {
        (Some((day, time)), Some((now_day, _))) if day == now_day => time.into(),
        _ => said,
    }
}

pub(crate) fn format_rfc3339_millis(ms: i64) -> String {
    let dt = from_millis(ms).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.millisecond(),
    )
}

pub(crate) fn format_compact_ms(ms: i64) -> String {
    let dt = from_millis(ms).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.millisecond(),
    )
}

pub(crate) mod ymd_serde {
    use serde::{Deserialize, Deserializer, Serializer, de};
    use time::Date;

    pub fn serialize<S: Serializer>(date: &Date, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&super::format_date(*date))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Date, D::Error> {
        let s = String::deserialize(d)?;
        super::parse_date(&s).ok_or_else(|| de::Error::custom("expected YYYY-MM-DD"))
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use super::*;

    #[test]
    fn parses_strict_yyyy_mm_dd_and_roundtrips_via_serde() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Boxed {
            #[serde(with = "ymd_serde")]
            date: Date,
        }

        let d = parse_date("2024-02-29").unwrap();
        assert_eq!(format_date(d), "2024-02-29");
        let json = serde_json::to_string(&Boxed { date: d }).unwrap();
        assert_eq!(json, r#"{"date":"2024-02-29"}"#);
        assert_eq!(
            serde_json::from_str::<Boxed>(&json).unwrap(),
            Boxed { date: d }
        );

        for bad in [
            "",
            "2026-02-29",
            "2026-13-01",
            "2026-1-1",
            "20260101",
            "+026-01-01",
            "2026-01-01T00:00:00Z",
        ] {
            assert_eq!(parse_date(bad), None, "{bad}");
            assert!(
                serde_json::from_str::<Boxed>(&format!(r#"{{"date":"{bad}"}}"#)).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn parses_rfc3339_timestamps_with_offsets_and_fractional_seconds() {
        assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(
            rfc3339_ms("2026-11-12T23:10:10.42849+05:00"),
            rfc3339_ms("2026-11-12T18:10:10.428Z")
        );
        assert_eq!(rfc3339_ms("1969-12-31T23:59:59.500Z"), Some(-500));
        assert_eq!(rfc3339_ms("1969-12-31T23:59:59.500100Z"), Some(-500));
        assert_eq!(rfc3339_ms("invalid"), None);
    }

    #[test]
    fn formats_local_times_with_the_date_of_another_day() {
        assert_eq!(stamp(2026, 10, 4, 15, 5), "Nov 4, 2026, 3:05 PM");
        assert_eq!(stamp(2026, 0, 1, 0, 30), "Jan 1, 2026, 12:30 AM");
        assert_eq!(stamp(2026, 0, 1, 12, 0), "Jan 1, 2026, 12:00 PM");
        assert!(when(0).contains("19"));
        let now = crate::os::now();
        assert!(!at(now, now).contains(','));
        assert_eq!(at(now + 2 * 86_400, now), when(now + 2 * 86_400));
    }

    #[test]
    fn formats_utc_timestamps_and_falls_back_on_out_of_range() {
        let ms = rfc3339_ms("2026-12-21T08:09:05.042Z").unwrap();
        let dt = from_millis(ms).unwrap();
        assert_eq!(format_date(dt.date()), "2026-12-21");
        assert_eq!(format_hms(ms / 1_000), "08:09:05");
        assert_eq!(format_utc(dt), "2026-12-21 08:09:05 UTC");
        assert_eq!(format_rfc3339_millis(ms), "2026-12-21T08:09:05.042Z");
        assert_eq!(format_compact_ms(ms), "20261221-080905-042");

        assert_eq!(from_millis(i64::MAX), None);
        assert_eq!(format_rfc3339_millis(i64::MAX), "1970-01-01T00:00:00.000Z");
        assert_eq!(format_compact_ms(i64::MAX), "19700101-000000-000");
        assert_eq!(format_hms(i64::MAX), "00:00:00");
    }
}
