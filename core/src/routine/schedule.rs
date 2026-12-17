//! When a routine is due. All of it works on unix ms and a time zone, so the
//! tests can use zones with a skipped and a repeated hour.

use super::{Days, Schedule, State};
use chrono::{DateTime, Datelike, LocalResult, NaiveDate, TimeZone, Utc};

/// A run that starts more than this long after its slot is `late`.
pub const LATE_AFTER_MS: u64 = 120_000;
/// How many days `last_slot_in` looks back and `next_slot` looks ahead.
const DAYS_AROUND: i64 = 8;

fn local_date<Tz: TimeZone>(ms: u64, tz: &Tz) -> Option<NaiveDate> {
    let utc: DateTime<Utc> = DateTime::from_timestamp_millis(i64::try_from(ms).ok()?)?;
    Some(utc.with_timezone(tz).date_naive())
}

/// The slots of one local day, oldest first. A local time that doesn't exist
/// is skipped; one that happens twice counts once, at the earlier time.
fn slots_on<Tz: TimeZone>(s: &Schedule, date: NaiveDate, tz: &Tz) -> Vec<u64> {
    let minutes: Vec<u32> = match s {
        Schedule::Every { minutes, window, days } => {
            if !days.has(date.weekday().num_days_from_monday()) {
                return vec![];
            }
            let (from, to) = window.map_or((0, 1439), |w| (u32::from(w.from), u32::from(w.to).min(1439)));
            (from..=to).step_by((*minutes).max(1) as usize).collect()
        }
        Schedule::At { times, days } => {
            if !days.has(date.weekday().num_days_from_monday()) {
                return vec![];
            }
            times.iter().map(|&t| u32::from(t)).filter(|&t| t < 1440).collect()
        }
        Schedule::Once { .. } | Schedule::Manual => return vec![],
    };
    let mut slots: Vec<u64> = minutes
        .into_iter()
        .filter_map(|m| {
            let naive = date.and_hms_opt(m / 60, m % 60, 0)?;
            let t = match tz.from_local_datetime(&naive) {
                LocalResult::Single(t) | LocalResult::Ambiguous(t, _) => t,
                LocalResult::None => return None,
            };
            u64::try_from(t.timestamp_millis()).ok()
        })
        .collect();
    slots.sort_unstable();
    slots.dedup();
    slots
}

/// The latest slot in `(after, until]`. `Every` and `At` look back at most 8 days.
pub fn last_slot_in<Tz: TimeZone>(s: &Schedule, after: u64, until: u64, tz: &Tz) -> Option<u64> {
    match s {
        Schedule::Once { at } => (*at > after && *at <= until).then_some(*at),
        Schedule::Manual => None,
        _ if until <= after => None,
        _ => {
            let last = local_date(until, tz)?;
            (0..=DAYS_AROUND).find_map(|back| {
                let date = last - chrono::Duration::days(back);
                slots_on(s, date, tz).into_iter().filter(|&x| x > after && x <= until).max()
            })
        }
    }
}

/// The first slot after `after`, looking ahead 8 days. `Manual` and a `Once`
/// in the past have none.
pub fn next_slot<Tz: TimeZone>(s: &Schedule, after: u64, tz: &Tz) -> Option<u64> {
    match s {
        Schedule::Once { at } => (*at > after).then_some(*at),
        Schedule::Manual => None,
        _ => {
            let first = local_date(after, tz)?;
            (0..=DAYS_AROUND).find_map(|ahead| {
                let date = first + chrono::Duration::days(ahead);
                slots_on(s, date, tz).into_iter().find(|&x| x > after)
            })
        }
    }
}

/// The one slot to run now, if any: the latest slot since `state.since`, up to
/// `now`, and whether it is late. Slots missed before it are not run.
pub fn due<Tz: TimeZone>(s: &Schedule, state: &State, now: u64, tz: &Tz) -> Option<(u64, bool)> {
    let slot = last_slot_in(s, state.since, now, tz)?;
    Some((slot, now - slot > LATE_AFTER_MS))
}

fn days_words(d: Days) -> Option<String> {
    const NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    match d.0 & 0b111_1111 {
        0 | 0b111_1111 => None,
        m if m == Days::WEEKDAYS.0 => Some("weekdays".into()),
        m if m == Days::WEEKENDS.0 => Some("weekends".into()),
        m => Some((0..7).filter(|i| m & (1 << i) != 0).map(|i| NAMES[i]).collect::<Vec<_>>().join(", ")),
    }
}

fn clock(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The schedule in words, with a `Once` time in `tz`.
pub fn words_in<Tz: TimeZone>(s: &Schedule, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    match s {
        Schedule::Every { minutes, window, days } => {
            let every = if minutes % 60 == 0 { format!("every {} h", minutes / 60) } else { format!("every {minutes} min") };
            let tail: Vec<String> = days_words(*days).into_iter().chain(window.map(|w| format!("{}–{}", clock(w.from), clock(w.to)))).collect();
            if tail.is_empty() { every } else { format!("{every}, {}", tail.join(" ")) }
        }
        Schedule::At { times, days } => {
            let mut times: Vec<String> = {
                let mut sorted = times.clone();
                sorted.sort_unstable();
                sorted.dedup();
                sorted.into_iter().map(clock).collect()
            };
            let last = times.pop().unwrap_or_default();
            let at = if times.is_empty() { last } else { format!("{} and {last}", times.join(", ")) };
            match days_words(*days) {
                Some(d) => format!("{d} at {at}"),
                None => format!("every day at {at}"),
            }
        }
        Schedule::Once { at } => format!("once, {}", crate::work::due::words_in(*at, tz)),
        Schedule::Manual => "only when asked".into(),
    }
}

/// `words_in` on this machine's clock.
pub fn words(s: &Schedule) -> String {
    words_in(s, &chrono::Local)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routine::Window;
    use crate::work::due::parse_in;
    use crate::work::due::test_zone::Dst;
    use chrono::Utc;

    fn t<Tz: TimeZone>(text: &str, tz: &Tz) -> u64 {
        parse_in(text, tz).unwrap()
    }

    const MIN: u64 = 60_000;

    #[test]
    fn every_15_min_in_a_window_on_weekdays() {
        let s = Schedule::Every { minutes: 15, window: Some(Window { from: 480, to: 1140 }), days: Days::WEEKDAYS };
        let u = Utc;
        // 2026-12-18 is a Friday.
        assert_eq!(next_slot(&s, t("2026-12-18T18:50", &u), &u), Some(t("2026-12-18T19:00", &u)));
        assert_eq!(next_slot(&s, t("2026-12-18T19:01", &u), &u), Some(t("2026-12-21T08:00", &u)));
        assert_eq!(next_slot(&s, t("2026-12-18T07:00", &u), &u), Some(t("2026-12-18T08:00", &u)));
        assert_eq!(next_slot(&s, t("2026-12-18T08:00", &u), &u), Some(t("2026-12-18T08:15", &u)));
    }

    #[test]
    fn at_times_on_chosen_days() {
        let s = Schedule::At { times: vec![540, 1050], days: Days(0b000_0101) };
        let u = Utc;
        assert_eq!(next_slot(&s, t("2026-12-21T10:00", &u), &u), Some(t("2026-12-21T17:30", &u)));
        assert_eq!(next_slot(&s, t("2026-12-21T18:00", &u), &u), Some(t("2026-12-23T09:00", &u)));
        assert_eq!(last_slot_in(&s, t("2026-12-20T00:00", &u), t("2026-12-23T12:00", &u), &u), Some(t("2026-12-23T09:00", &u)));
    }

    #[test]
    fn once_in_the_past_is_due_once_and_late() {
        let u = Utc;
        let at = t("2026-12-18T15:00", &u);
        let s = Schedule::Once { at };
        let now = at + 60 * MIN;
        assert_eq!(due(&s, &State { since: at - 1, failures: 0 }, now, &u), Some((at, true)));
        assert_eq!(due(&s, &State { since: at, failures: 0 }, now, &u), None);
        assert_eq!(due(&s, &State { since: 0, failures: 0 }, at - 1, &u), None);
        assert_eq!(next_slot(&s, at - 1, &u), Some(at));
        assert_eq!(next_slot(&s, at, &u), None);
    }

    #[test]
    fn a_missed_run_runs_once_and_late() {
        let u = Utc;
        let s = Schedule::Every { minutes: 15, window: None, days: Days(0) };
        let state = State { since: t("2026-12-18T09:00", &u), failures: 0 };
        assert_eq!(due(&s, &state, t("2026-12-18T13:07", &u), &u), Some((t("2026-12-18T13:00", &u), true)));
        // Within 2 minutes of the slot it is on time.
        assert_eq!(due(&s, &state, t("2026-12-18T13:01", &u), &u), Some((t("2026-12-18T13:00", &u), false)));
        assert_eq!(due(&s, &state, t("2026-12-18T13:02", &u), &u), Some((t("2026-12-18T13:00", &u), false)));
        assert_eq!(due(&s, &state, t("2026-12-18T13:03", &u), &u), Some((t("2026-12-18T13:00", &u), true)));
        // Once the slot is consumed nothing is due until the next.
        let consumed = State { since: t("2026-12-18T13:00", &u), failures: 0 };
        assert_eq!(due(&s, &consumed, t("2026-12-18T13:07", &u), &u), None);
        // A week asleep still gives one run.
        assert_eq!(due(&s, &state, t("2026-12-25T08:20", &u), &u), Some((t("2026-12-25T08:15", &u), true)));
    }

    #[test]
    fn manual_is_never_due() {
        let u = Utc;
        let state = State::default();
        assert_eq!(due(&Schedule::Manual, &state, t("2026-12-18T13:07", &u), &u), None);
        assert_eq!(next_slot(&Schedule::Manual, 0, &u), None);
        assert_eq!(last_slot_in(&Schedule::Manual, 0, u64::MAX / 2, &u), None);
    }

    #[test]
    fn slots_skip_a_missing_hour_and_dont_repeat() {
        let s = Schedule::Every { minutes: 15, window: None, days: Days(0) };
        let z = Dst;
        // Spring: local 01:00-02:00 on 29 March doesn't exist.
        let day = NaiveDate::from_ymd_opt(2026, 3, 29).unwrap();
        assert_eq!(slots_on(&s, day, &z).len(), 92);
        let before = t("2026-03-29T00:45", &chrono::FixedOffset::east_opt(0).unwrap());
        assert_eq!(next_slot(&s, before - 1, &z), Some(before));
        // After 00:45 the next slot is local 02:00, which is 01:00 UTC.
        assert_eq!(next_slot(&s, before, &z), Some(before + 15 * MIN));
        // Autumn: local 01:00-02:00 on 25 October happens twice; each slot counts once.
        let day = NaiveDate::from_ymd_opt(2026, 10, 25).unwrap();
        let slots = slots_on(&s, day, &z);
        assert_eq!(slots.len(), 96);
        assert!(slots.windows(2).all(|w| w[0] < w[1]));
        // 01:45 summer time (00:45 UTC) is followed by local 02:00 (02:00 UTC), not by the repeat.
        let utc = chrono::FixedOffset::east_opt(0).unwrap();
        let last_first_pass = t("2026-10-25T00:45", &utc);
        assert!(slots.contains(&last_first_pass));
        assert_eq!(next_slot(&s, last_first_pass, &z), Some(t("2026-10-25T02:00", &utc)));
        // Looking back works the same way.
        assert_eq!(last_slot_in(&s, last_first_pass, t("2026-10-25T01:50", &utc), &z), None);
        assert_eq!(last_slot_in(&s, last_first_pass, t("2026-10-25T02:10", &utc), &z), Some(t("2026-10-25T02:00", &utc)));
        // At a time inside the gap never runs on that day; inside the repeat it runs once.
        let at = Schedule::At { times: vec![75], days: Days(0) };
        assert!(slots_on(&at, NaiveDate::from_ymd_opt(2026, 3, 29).unwrap(), &z).is_empty());
        assert_eq!(slots_on(&at, NaiveDate::from_ymd_opt(2026, 10, 25).unwrap(), &z), vec![t("2026-10-25T00:15", &utc)]);
    }

    #[test]
    fn schedule_words() {
        let every = Schedule::Every { minutes: 15, window: Some(Window { from: 480, to: 1140 }), days: Days::WEEKDAYS };
        assert_eq!(words(&every), "every 15 min, weekdays 08:00–19:00");
        assert_eq!(words(&Schedule::Every { minutes: 120, window: None, days: Days(0) }), "every 2 h");
        assert_eq!(words(&Schedule::Every { minutes: 90, window: None, days: Days(0) }), "every 90 min");
        assert_eq!(words(&Schedule::Every { minutes: 30, window: Some(Window { from: 540, to: 600 }), days: Days(0) }), "every 30 min, 09:00–10:00");
        assert_eq!(words(&Schedule::Every { minutes: 30, window: None, days: Days::WEEKENDS }), "every 30 min, weekends");
        assert_eq!(words(&Schedule::At { times: vec![540], days: Days::WEEKDAYS }), "weekdays at 09:00");
        assert_eq!(words(&Schedule::At { times: vec![1050, 540], days: Days(0b101) }), "Mon, Wed at 09:00 and 17:30");
        assert_eq!(words(&Schedule::At { times: vec![540, 720, 1050], days: Days(127) }), "every day at 09:00, 12:00 and 17:30");
        assert_eq!(words(&Schedule::Manual), "only when asked");
        let once = Schedule::Once { at: 1_797_606_000_000 };
        assert_eq!(words_in(&once, &Utc), "once, Friday 18 Dec at 15:00");
        assert!(words(&once).starts_with("once, "));
    }
}
