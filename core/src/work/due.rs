//! Due times: local wall-clock text turned into unix milliseconds, and back
//! into words. The one place that knows about time zones.

use chrono::{DateTime, Local, LocalResult, NaiveDateTime, TimeZone};

const UNREADABLE: &str = "I couldn't read that time.";
const SKIPPED: &str = "That time doesn't exist on this machine's clock.";

/// Reads `YYYY-MM-DDTHH:MM` (seconds optional, `T` or a space) as a wall
/// clock time in `tz`. A time that happens twice is the earlier one.
pub fn parse_in<Tz: TimeZone>(text: &str, tz: &Tz) -> Result<u64, String> {
    let text = text.trim();
    let naive = ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(text, f).ok())
        .ok_or_else(|| UNREADABLE.to_string())?;
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(t) => to_ms(t),
        LocalResult::Ambiguous(first, _) => to_ms(first),
        LocalResult::None => Err(SKIPPED.into()),
    }
}

fn to_ms<Tz: TimeZone>(t: DateTime<Tz>) -> Result<u64, String> {
    u64::try_from(t.timestamp_millis()).map_err(|_| UNREADABLE.to_string())
}

/// `parse_in` on this machine's clock.
pub fn parse_local(text: &str) -> Result<u64, String> {
    parse_in(text, &Local)
}

/// A due time in words, in `tz`: "Friday 18 Dec at 15:00".
pub fn words_in<Tz: TimeZone>(ms: u64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match i64::try_from(ms).ok().and_then(DateTime::from_timestamp_millis) {
        Some(t) => t.with_timezone(tz).format("%A %-d %b at %H:%M").to_string(),
        None => String::new(),
    }
}

/// `words_in` on this machine's clock.
pub fn words(ms: u64) -> String {
    words_in(ms, &Local)
}

/// A time as `YYYY-MM-DDTHH:MM` in local time, the form `parse_local` reads.
pub fn local_text(ms: u64) -> String {
    i64::try_from(ms).ok().and_then(DateTime::from_timestamp_millis).map(|t| t.with_timezone(&Local).format("%Y-%m-%dT%H:%M").to_string()).unwrap_or_default()
}

/// The line that tells a model what time it is, so it can turn "Thursday at 3" into text.
pub fn now_line(now: u64) -> String {
    let at = i64::try_from(now).ok().and_then(DateTime::from_timestamp_millis).map(|t| t.with_timezone(&Local));
    let (date, local) = match at {
        Some(t) => (t.format("%A %-d %b %Y at %H:%M").to_string(), t.format("%Y-%m-%dT%H:%M").to_string()),
        None => Default::default(),
    };
    format!("It is now {date} ({local}, this machine's local time).")
}

/// A due time has to be after `now`.
pub fn check_future(due: u64, now: u64) -> Result<(), String> {
    if due <= now {
        return Err("That time has already passed.".into());
    }
    Ok(())
}

/// Hand-made time zones for tests (no tz database is available).
#[cfg(test)]
pub(crate) mod test_zone {
    use chrono::{FixedOffset, LocalResult, NaiveDate, NaiveDateTime, TimeZone};

    /// Every local time is skipped (`Gap(false)`) or happens twice (`Gap(true)`).
    #[derive(Clone, Copy)]
    pub struct Gap(pub bool);
    impl TimeZone for Gap {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Gap(false)
        }
        fn offset_from_local_date(&self, _: &NaiveDate) -> LocalResult<FixedOffset> {
            LocalResult::None
        }
        fn offset_from_local_datetime(&self, _: &NaiveDateTime) -> LocalResult<FixedOffset> {
            let utc = FixedOffset::east_opt(0).unwrap();
            if self.0 { LocalResult::Ambiguous(utc, utc) } else { LocalResult::None }
        }
        fn offset_from_utc_date(&self, _: &NaiveDate) -> FixedOffset {
            FixedOffset::east_opt(0).unwrap()
        }
        fn offset_from_utc_datetime(&self, _: &NaiveDateTime) -> FixedOffset {
            FixedOffset::east_opt(0).unwrap()
        }
    }

    /// A zone like Europe/London in 2026: UTC in winter, UTC+1 in summer.
    /// On 2026-03-29 local 01:00-02:00 does not exist; on 2026-10-25 it happens twice.
    #[derive(Clone, Copy)]
    pub struct Dst;
    fn at(y: i32, m: u32, d: u32, h: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(y, m, d).unwrap().and_hms_opt(h, 0, 0).unwrap()
    }
    fn winter() -> FixedOffset {
        FixedOffset::east_opt(0).unwrap()
    }
    fn summer() -> FixedOffset {
        FixedOffset::east_opt(3600).unwrap()
    }
    impl TimeZone for Dst {
        type Offset = FixedOffset;
        fn from_offset(_: &FixedOffset) -> Self {
            Dst
        }
        fn offset_from_local_date(&self, d: &NaiveDate) -> LocalResult<FixedOffset> {
            self.offset_from_local_datetime(&d.and_hms_opt(12, 0, 0).unwrap())
        }
        fn offset_from_local_datetime(&self, l: &NaiveDateTime) -> LocalResult<FixedOffset> {
            let (gap_start, gap_end) = (at(2026, 3, 29, 1), at(2026, 3, 29, 2));
            let (rep_start, rep_end) = (at(2026, 10, 25, 1), at(2026, 10, 25, 2));
            if *l >= gap_start && *l < gap_end {
                LocalResult::None
            } else if *l >= rep_start && *l < rep_end {
                LocalResult::Ambiguous(summer(), winter())
            } else if *l >= gap_end && *l < rep_start {
                LocalResult::Single(summer())
            } else if *l >= rep_end || *l < gap_start {
                LocalResult::Single(winter())
            } else {
                LocalResult::None
            }
        }
        fn offset_from_utc_date(&self, d: &NaiveDate) -> FixedOffset {
            self.offset_from_utc_datetime(&d.and_hms_opt(12, 0, 0).unwrap())
        }
        fn offset_from_utc_datetime(&self, u: &NaiveDateTime) -> FixedOffset {
            if *u >= at(2026, 3, 29, 1) && *u < at(2026, 10, 25, 1) { summer() } else { winter() }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_local_text_in_a_zone() {
        let utc = chrono::Utc;
        assert_eq!(parse_in("2026-12-18T15:00", &utc), Ok(1_797_606_000_000));
        assert_eq!(parse_in("2026-12-18 15:00:30", &utc), Ok(1_797_606_030_000));
        let plus1 = chrono::FixedOffset::east_opt(3600).unwrap();
        assert_eq!(parse_in("2026-12-18T16:00", &plus1), Ok(1_797_606_000_000));
        assert_eq!(parse_in("Thursday at 3", &utc), Err("I couldn't read that time.".into()));
    }

    #[test]
    fn a_skipped_time_is_refused_and_an_ambiguous_one_is_the_earlier() {
        let ny = chrono::FixedOffset::west_opt(5 * 3600).unwrap();
        assert!(parse_in("2026-12-18T15:00", &ny).is_ok());
        // A zone with real transitions is not available without a tz database;
        // exercise both arms with a hand-made zone.
        use super::test_zone::Gap;
        assert_eq!(parse_in("2026-12-18T15:00", &Gap(false)), Err("That time doesn't exist on this machine's clock.".into()));
        assert_eq!(parse_in("2026-12-18T15:00", &Gap(true)), Ok(1_797_606_000_000));
    }

    #[test]
    fn says_a_time_in_words() {
        assert_eq!(words_in(1_797_606_000_000, &chrono::Utc), "Friday 18 Dec at 15:00");
    }

    #[test]
    fn the_now_line_says_the_local_time() {
        let l = now_line(1_797_606_000_000);
        assert!(l.starts_with("It is now ") && l.ends_with(", this machine's local time)."), "{l}");
        // The model has to write YYYY-MM-DD, so the line carries the full local date and time.
        let local = DateTime::from_timestamp_millis(1_797_606_000_000).unwrap().with_timezone(&Local).format("%Y-%m-%dT%H:%M").to_string();
        assert!(l.contains(&local), "{l}");
    }

    #[test]
    fn a_past_time_is_refused() {
        assert_eq!(check_future(10, 10), Err("That time has already passed.".into()));
        assert_eq!(check_future(11, 10), Ok(()));
    }
}
