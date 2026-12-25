//! Writes points in time and durations as text.

use std::{
    mem::MaybeUninit,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use libc::{time_t, tm};

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// The time of day in the Mac's time zone.
pub fn clock_time(time: SystemTime) -> String {
    let (local, millis) = calendar_time(time, libc::localtime_r);
    format!(
        "{:02}:{:02}:{:02}.{millis:03}",
        local.tm_hour, local.tm_min, local.tm_sec
    )
}

/// The date in the Mac's time zone, such as `2025-12-23`.
pub fn local_date(time: SystemTime) -> String {
    let (local, _) = calendar_time(time, libc::localtime_r);
    let (year, month) = (local.tm_year + 1900, local.tm_mon + 1);
    format!("{year}-{month:02}-{:02}", local.tm_mday)
}

/// The time of day, or something like `Dec 23 15:10` if that was not today.
pub fn date_or_time(time: SystemTime) -> String {
    if local_date(time) == local_date(SystemTime::now()) {
        return clock_time(time);
    }
    let (local, _) = calendar_time(time, libc::localtime_r);
    let month = MONTHS[local.tm_mon as usize];
    format!(
        "{month} {} {:02}:{:02}",
        local.tm_mday, local.tm_hour, local.tm_min
    )
}

/// `time` as ISO 8601.
pub fn utc_time(time: SystemTime) -> String {
    let (utc, millis) = calendar_time(time, libc::gmtime_r);
    format!(
        "{}-{:02}-{:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        utc.tm_year + 1900,
        utc.tm_mon + 1,
        utc.tm_mday,
        utc.tm_hour,
        utc.tm_min,
        utc.tm_sec
    )
}

/// Reads ISO 8601 with a time zone.
pub fn parse_time(text: &str) -> Option<SystemTime> {
    let (date, rest) = text.split_once('T')?;
    let (clock, zone) = rest.split_at(rest.find(['Z', '+', '-'])?);
    let numbers = |text: &str, separator| -> Option<Vec<i32>> {
        let parts = text.split(separator);
        parts.map(|it: &str| it.parse().ok()).collect()
    };
    let [year, month, day] = numbers(date, '-')?[..] else {
        return None;
    };
    let (minutes, seconds) = clock.rsplit_once(':')?;
    let [hour, minute] = numbers(minutes, ':')?[..] else {
        return None;
    };
    let ahead = if zone == "Z" {
        0
    } else {
        let [hours, minutes] = numbers(&zone[1..], ':')?[..] else {
            return None;
        };
        let ahead = i64::from(hours) * 60 + i64::from(minutes);
        if zone.starts_with('-') { -ahead } else { ahead }
    };
    // SAFETY: an all-zero `tm` is a valid value.
    let mut calendar: tm = unsafe { MaybeUninit::zeroed().assume_init() };
    calendar.tm_year = year.checked_sub(1900)?;
    calendar.tm_mon = month.checked_sub(1)?;
    calendar.tm_mday = day;
    calendar.tm_hour = hour;
    calendar.tm_min = minute;
    // SAFETY: the pointer is valid for the call.
    let minute_start = unsafe { libc::timegm(&mut calendar) };
    // Before 1970, or not a date at all.
    if minute_start < 0 {
        return None;
    }
    let millis = (seconds.parse::<f64>().ok()? * 1000.).round() as i64;
    let since_epoch = (minute_start - ahead * 60).checked_mul(1000)?;
    let since_epoch = u64::try_from(since_epoch.checked_add(millis)?).ok()?;
    UNIX_EPOCH.checked_add(Duration::from_millis(since_epoch))
}

pub fn format_elapsed(elapsed: Duration) -> String {
    format!("{} ms", elapsed.as_millis())
}

pub fn format_waiting(waiting: Duration) -> String {
    format!("{} s", waiting.as_secs())
}

/// The date and the time of day, which the standard library does not know, and the milliseconds.
/// `convert` is `localtime_r` or `gmtime_r`.
fn calendar_time(
    time: SystemTime,
    convert: unsafe extern "C" fn(*const time_t, *mut tm) -> *mut tm,
) -> (tm, u32) {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since_epoch.as_secs() as time_t;
    let mut calendar = MaybeUninit::<tm>::zeroed();
    // SAFETY: both pointers are valid for the call, and an all-zero `tm` is a valid value even
    // when the call fails.
    let calendar = unsafe {
        convert(&seconds, calendar.as_mut_ptr());
        calendar.assume_init()
    };
    (calendar, since_epoch.subsec_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_times_it_writes() {
        let time = UNIX_EPOCH + Duration::from_millis(1_766_480_592_042);
        assert_eq!(parse_time(&utc_time(time)), Some(time));
        assert_eq!(parse_time("2025-12-23T12:03:12.042+03:00"), Some(time));
        assert_eq!(parse_time("2025-12-23T04:33:12.0420-04:30"), Some(time));

        for wrong in [
            "",
            "2025-12-23",
            "2025-12T09:03:12Z",
            "xT09:03:12Z",
            "1-1-1T1:1:1Z",
        ] {
            assert_eq!(parse_time(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn writes_the_date_of_another_day() {
        let now = SystemTime::now();
        assert_eq!(date_or_time(now), clock_time(now));
        // Noon, so that it is the same day in most time zones.
        let time = parse_time("2025-12-23T12:03:12Z").unwrap();
        assert!(date_or_time(time).starts_with("Dec 2"));
    }

    #[test]
    fn counts_minutes_to_milliseconds() {
        // Time zones differ by whole quarters of an hour.
        let time = clock_time(UNIX_EPOCH + Duration::from_millis((9 * 60 + 5) * 1000 + 42));

        assert_eq!(&time[6..], "05.042");
        let minutes: u32 = time[3..5].parse().unwrap();
        assert_eq!(minutes % 15, 9);
    }
}
