//! Scheduled-send time presets and custom date-time parsing for the composer.

use std::time::{Duration, SystemTime};

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// One-click schedule presets offered in the compose "Send later" bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulePreset {
    InOneHour,
    TomorrowMorning,
    TomorrowAfternoon,
    MondayMorning,
}

impl SchedulePreset {
    pub const ALL: [Self; 4] = [
        Self::InOneHour,
        Self::TomorrowMorning,
        Self::TomorrowAfternoon,
        Self::MondayMorning,
    ];

    /// Resolve this preset relative to the current local wall clock.
    pub fn resolve_now(self) -> SystemTime {
        let tz = TimeZone::system();
        let now = Timestamp::now().to_zoned(tz.clone());
        let ts = self.resolve_from(&now, &tz);
        timestamp_to_system_time(ts)
    }

    /// Resolve relative to `now` in `tz` (deterministic for tests).
    pub fn resolve_from(self, now: &jiff::Zoned, tz: &TimeZone) -> Timestamp {
        match self {
            Self::InOneHour => now
                .timestamp()
                .checked_add(1.hour())
                .unwrap_or_else(|_| now.timestamp()),
            Self::TomorrowMorning => {
                let tomorrow = now.date().tomorrow().unwrap_or(now.date());
                local_datetime_to_ts(tomorrow, Time::constant(8, 0, 0, 0), tz, now.timestamp())
            }
            Self::TomorrowAfternoon => {
                let tomorrow = now.date().tomorrow().unwrap_or(now.date());
                local_datetime_to_ts(tomorrow, Time::constant(13, 0, 0, 0), tz, now.timestamp())
            }
            Self::MondayMorning => {
                let mut d = now.date().tomorrow().unwrap_or(now.date());
                while d.weekday() != Weekday::Monday {
                    d = d.tomorrow().unwrap_or(d);
                }
                local_datetime_to_ts(d, Time::constant(8, 0, 0, 0), tz, now.timestamp())
            }
        }
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::InOneHour => "compose.schedule.in_one_hour",
            Self::TomorrowMorning => "compose.schedule.tomorrow_morning",
            Self::TomorrowAfternoon => "compose.schedule.tomorrow_afternoon",
            Self::MondayMorning => "compose.schedule.monday_morning",
        }
    }
}

/// Default placeholder value shown in the custom schedule input (`tomorrow 09:00`).
pub fn default_custom_input() -> String {
    let tz = TimeZone::system();
    let now = Timestamp::now().to_zoned(tz);
    let tomorrow = now.date().tomorrow().unwrap_or(now.date());
    format!(
        "{:04}-{:02}-{:02} 09:00",
        tomorrow.year(),
        tomorrow.month(),
        tomorrow.day()
    )
}

/// Parse a user-entered `YYYY-MM-DD HH:MM` (or `YYYY-MM-DDTHH:MM`) local
/// timestamp and verify that it is strictly in the future.
pub fn parse_custom_schedule(input: &str) -> Result<SystemTime, String> {
    parse_custom_schedule_at(input, Timestamp::now(), &TimeZone::system())
}

fn parse_custom_schedule_at(
    input: &str,
    now: Timestamp,
    tz: &TimeZone,
) -> Result<SystemTime, String> {
    let trimmed = input.trim();
    let normalized = trimmed.replace('T', " ");
    let mut parts = normalized.split_whitespace();
    let date_part = parts
        .next()
        .ok_or_else(|| rust_i18n::t!("compose.schedule.invalid_format").into_owned())?;
    let time_part = parts
        .next()
        .ok_or_else(|| rust_i18n::t!("compose.schedule.invalid_format").into_owned())?;
    if parts.next().is_some() {
        return Err(rust_i18n::t!("compose.schedule.invalid_format").into_owned());
    }

    let date: Date = date_part
        .parse()
        .map_err(|_| rust_i18n::t!("compose.schedule.invalid_format").into_owned())?;
    let time: Time = time_part
        .parse()
        .map_err(|_| rust_i18n::t!("compose.schedule.invalid_format").into_owned())?;
    let dt = DateTime::from_parts(date, time);
    let zoned = dt
        .to_zoned(tz.clone())
        .map_err(|_| rust_i18n::t!("compose.schedule.invalid_format").into_owned())?;
    let ts = zoned.timestamp();
    if ts <= now {
        return Err(rust_i18n::t!("compose.schedule.must_be_future").into_owned());
    }
    Ok(timestamp_to_system_time(ts))
}

/// Format a scheduled `SystemTime` for status toast confirmation in local time.
pub fn format_scheduled_confirmation(when: SystemTime) -> String {
    let secs = when
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed());
    let tz = TimeZone::system();
    let zoned = Timestamp::from_second(secs)
        .unwrap_or_else(|_| Timestamp::now())
        .to_zoned(tz);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        zoned.year(),
        zoned.month(),
        zoned.day(),
        zoned.hour(),
        zoned.minute()
    )
}

fn local_datetime_to_ts(date: Date, time: Time, tz: &TimeZone, fallback: Timestamp) -> Timestamp {
    DateTime::from_parts(date, time)
        .to_zoned(tz.clone())
        .map(|z| z.timestamp())
        .unwrap_or(fallback)
}

fn timestamp_to_system_time(ts: Timestamp) -> SystemTime {
    let secs = ts.as_second().max(0).cast_unsigned();
    SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_resolve_deterministically_in_utc() {
        let tz = TimeZone::UTC;
        // Sunday 2026-12-06 15:30 UTC
        let now = DateTime::constant(2026, 12, 6, 15, 30, 0, 0)
            .to_zoned(tz.clone())
            .expect("zoned");

        let plus_1h = SchedulePreset::InOneHour
            .resolve_from(&now, &tz)
            .to_zoned(tz.clone());
        assert_eq!((plus_1h.hour(), plus_1h.minute()), (16, 30));

        let tmrw_am = SchedulePreset::TomorrowMorning
            .resolve_from(&now, &tz)
            .to_zoned(tz.clone());
        assert_eq!((tmrw_am.day(), tmrw_am.hour()), (7, 8));

        let tmrw_pm = SchedulePreset::TomorrowAfternoon
            .resolve_from(&now, &tz)
            .to_zoned(tz.clone());
        assert_eq!((tmrw_pm.day(), tmrw_pm.hour()), (7, 13));

        // Next Monday from Sunday Dec 6 is Monday Dec 7 at 08:00.
        let mon = SchedulePreset::MondayMorning
            .resolve_from(&now, &tz)
            .to_zoned(tz.clone());
        assert_eq!(
            (mon.day(), mon.weekday(), mon.hour()),
            (7, Weekday::Monday, 8)
        );
    }

    #[test]
    fn custom_schedule_accepts_future_and_rejects_past_or_malformed() {
        let tz = TimeZone::UTC;
        let now = DateTime::constant(2026, 12, 6, 15, 30, 0, 0)
            .to_zoned(tz.clone())
            .expect("zoned")
            .timestamp();

        assert!(parse_custom_schedule_at("2026-12-07 09:15", now, &tz).is_ok());
        assert!(parse_custom_schedule_at("2026-12-06 15:00", now, &tz).is_err());
        assert!(parse_custom_schedule_at("not-a-date", now, &tz).is_err());
    }
}
