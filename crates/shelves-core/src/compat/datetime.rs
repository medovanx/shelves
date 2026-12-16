//! .NET's `DateTime` (100 ns ticks since 0001-01-01 plus a kind), with System.Text.Json's ISO 8601 text form.

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Sub;

use chrono::{Datelike, Local, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Timelike, Utc};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Ticks (100 ns) in one millisecond.
pub const TICKS_PER_MILLISECOND: i64 = 10_000;
/// Ticks in one second.
pub const TICKS_PER_SECOND: i64 = 10_000_000;
/// Ticks in one minute.
pub const TICKS_PER_MINUTE: i64 = 600_000_000;
/// Ticks in one hour.
pub const TICKS_PER_HOUR: i64 = 36_000_000_000;
/// Ticks in one day.
pub const TICKS_PER_DAY: i64 = 864_000_000_000;
/// The ticks of 9999-12-31 23:59:59.9999999, the last valid `DateTime`.
pub const MAX_TICKS: i64 = 3_155_378_975_999_999_999;

/// `DateTimeKind`: whether a [`DateTime`] is local time, UTC, or neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DateTimeKind {
    /// Neither (the default, and what `new DateTime(y, m, d, ...)` gives).
    #[default]
    Unspecified,
    /// UTC (`DateTime.UtcNow`); written with a `Z`.
    Utc,
    /// The machine's local time (`DateTime.Now`); written with the local offset, such as `+02:00`.
    Local,
}

/// A .NET `DateTime`: a count of 100 ns ticks since 0001-01-01 00:00 and a [`DateTimeKind`].
///
/// Like .NET, equality, ordering and hashing use the ticks only and ignore the kind.
/// In JSON it is the string System.Text.Json writes (unescaped): `yyyy-MM-ddTHH:mm:ss`, then the fraction of a second
/// without trailing zeros (up to 7 digits), then `Z` (UTC), the local offset (local) or nothing.
/// Reading accepts what System.Text.Json accepts (see [`DateTime::parse_iso`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct DateTime {
    ticks: i64,
    kind: DateTimeKind,
}

/// A .NET `TimeSpan`: a signed count of 100 ns ticks (the difference of two [`DateTime`]s).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeSpan {
    /// The length in ticks.
    pub ticks: i64,
}

impl TimeSpan {
    /// A span of `ticks` ticks.
    pub const fn from_ticks(ticks: i64) -> Self {
        Self { ticks }
    }
    /// `TotalMilliseconds`.
    pub fn total_milliseconds(self) -> f64 {
        self.ticks as f64 / TICKS_PER_MILLISECOND as f64
    }
    /// `TotalSeconds`.
    pub fn total_seconds(self) -> f64 {
        self.ticks as f64 / TICKS_PER_SECOND as f64
    }
    /// `TotalMinutes`.
    pub fn total_minutes(self) -> f64 {
        self.ticks as f64 / TICKS_PER_MINUTE as f64
    }
    /// `TotalHours`.
    pub fn total_hours(self) -> f64 {
        self.ticks as f64 / TICKS_PER_HOUR as f64
    }
    /// `TotalDays`.
    pub fn total_days(self) -> f64 {
        self.ticks as f64 / TICKS_PER_DAY as f64
    }
}

impl DateTime {
    /// `DateTime.MinValue` (0001-01-01 00:00, unspecified), the default.
    pub const MIN_VALUE: DateTime = DateTime { ticks: 0, kind: DateTimeKind::Unspecified };
    /// `DateTime.MaxValue`.
    pub const MAX_VALUE: DateTime = DateTime { ticks: MAX_TICKS, kind: DateTimeKind::Unspecified };

    /// `new DateTime(ticks, kind)`, or `None` when the ticks are out of range.
    pub fn from_ticks(ticks: i64, kind: DateTimeKind) -> Option<Self> {
        (0..=MAX_TICKS).contains(&ticks).then_some(Self { ticks, kind })
    }

    /// `new DateTime(year, month, day, hour, minute, second)` (unspecified kind), or `None` when invalid.
    pub fn new(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Option<Self> {
        let n = NaiveDate::from_ymd_opt(year, month, day)?.and_hms_opt(hour, minute, second)?;
        Self::from_naive(n, DateTimeKind::Unspecified)
    }

    /// The same instant numbers with another kind (`DateTime.SpecifyKind`).
    pub fn with_kind(self, kind: DateTimeKind) -> Self {
        Self { ticks: self.ticks, kind }
    }

    /// The calendar date and time as a chrono value (to 100 ns), or `None` outside chrono's range.
    pub fn from_naive(n: NaiveDateTime, kind: DateTimeKind) -> Option<Self> {
        let days = i64::from(n.date().num_days_from_ce()) - 1;
        let t = n.time();
        let ticks = days
            .checked_mul(TICKS_PER_DAY)?
            .checked_add(i64::from(t.num_seconds_from_midnight()) * TICKS_PER_SECOND)?
            .checked_add(i64::from(t.nanosecond() / 100))?;
        Self::from_ticks(ticks, kind)
    }

    /// This date and time as a chrono value (no time zone attached).
    pub fn to_naive(self) -> NaiveDateTime {
        let days = self.ticks.div_euclid(TICKS_PER_DAY);
        let rem = self.ticks.rem_euclid(TICKS_PER_DAY);
        let date = NaiveDate::from_num_days_from_ce_opt((days + 1) as i32).unwrap_or(NaiveDate::MIN);
        let secs = (rem / TICKS_PER_SECOND) as u32;
        let nanos = ((rem % TICKS_PER_SECOND) * 100) as u32;
        date.and_time(NaiveTime::from_num_seconds_from_midnight_opt(secs, nanos).unwrap_or(NaiveTime::MIN))
    }

    /// `DateTime.Now`: the local time, kind local.
    pub fn now() -> Self {
        Self::from_naive(Local::now().naive_local(), DateTimeKind::Local).unwrap_or_default()
    }

    /// `DateTime.UtcNow`.
    pub fn utc_now() -> Self {
        Self::from_naive(Utc::now().naive_utc(), DateTimeKind::Utc).unwrap_or_default()
    }

    /// `DateTime.Today`: midnight of the local date, kind local.
    pub fn today() -> Self {
        Self::now().date()
    }

    /// `Ticks`.
    pub fn ticks(self) -> i64 {
        self.ticks
    }

    /// `Kind`.
    pub fn kind(self) -> DateTimeKind {
        self.kind
    }

    /// `Date`: midnight of the same day, same kind.
    pub fn date(self) -> Self {
        Self { ticks: self.ticks - self.ticks % TICKS_PER_DAY, kind: self.kind }
    }

    /// `Year`.
    pub fn year(self) -> i32 {
        self.to_naive().year()
    }
    /// `Month` (1 to 12).
    pub fn month(self) -> u32 {
        self.to_naive().month()
    }
    /// `Day` (1 to 31).
    pub fn day(self) -> u32 {
        self.to_naive().day()
    }
    /// `Hour`.
    pub fn hour(self) -> u32 {
        self.to_naive().hour()
    }
    /// `Minute`.
    pub fn minute(self) -> u32 {
        self.to_naive().minute()
    }
    /// `Second`.
    pub fn second(self) -> u32 {
        self.to_naive().second()
    }
    /// `Millisecond`.
    pub fn millisecond(self) -> u32 {
        ((self.ticks / TICKS_PER_MILLISECOND) % 1000) as u32
    }

    /// `AddTicks`. Panics when the result is out of range, as .NET throws.
    pub fn add_ticks(self, ticks: i64) -> Self {
        self.ticks
            .checked_add(ticks)
            .and_then(|t| Self::from_ticks(t, self.kind))
            .expect("The added or subtracted value results in an un-representable DateTime.")
    }

    /// .NET's `AddUnits`: the whole units and the fraction are each truncated to ticks.
    fn add_units(self, value: f64, ticks_per_unit: i64) -> Self {
        let integral = value.trunc();
        let fraction = value - integral;
        let ticks = (integral as i64).saturating_mul(ticks_per_unit).saturating_add((fraction * ticks_per_unit as f64) as i64);
        self.add_ticks(ticks)
    }

    /// `AddDays`.
    pub fn add_days(self, days: f64) -> Self {
        self.add_units(days, TICKS_PER_DAY)
    }
    /// `AddHours`.
    pub fn add_hours(self, hours: f64) -> Self {
        self.add_units(hours, TICKS_PER_HOUR)
    }
    /// `AddMinutes`.
    pub fn add_minutes(self, minutes: f64) -> Self {
        self.add_units(minutes, TICKS_PER_MINUTE)
    }
    /// `AddSeconds`.
    pub fn add_seconds(self, seconds: f64) -> Self {
        self.add_units(seconds, TICKS_PER_SECOND)
    }
    /// `AddMilliseconds`.
    pub fn add_milliseconds(self, ms: f64) -> Self {
        self.add_units(ms, TICKS_PER_MILLISECOND)
    }

    /// `ToUniversalTime`: local and unspecified times are taken as local time; UTC is returned as is.
    pub fn to_universal_time(self) -> Self {
        if self.kind == DateTimeKind::Utc {
            return self;
        }
        let offset = local_offset_ticks(self.to_naive());
        Self::from_ticks((self.ticks - offset).clamp(0, MAX_TICKS), DateTimeKind::Utc).unwrap_or_default()
    }

    /// `ToLocalTime`: UTC and unspecified times are taken as UTC; local is returned as is.
    pub fn to_local_time(self) -> Self {
        if self.kind == DateTimeKind::Local {
            return self;
        }
        utc_ticks_to_local(self.ticks).unwrap_or(Self { ticks: self.ticks, kind: DateTimeKind::Local })
    }

    /// The text System.Text.Json writes for this value, such as `2026-11-01T09:00:00.123+02:00`.
    pub fn to_iso_string(self) -> String {
        let n = self.to_naive();
        let mut s = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", n.year(), n.month(), n.day(), n.hour(), n.minute(), n.second());
        let fraction = self.ticks % TICKS_PER_SECOND;
        if fraction != 0 {
            let digits = format!("{fraction:07}");
            s.push('.');
            s.push_str(digits.trim_end_matches('0'));
        }
        match self.kind {
            DateTimeKind::Unspecified => {}
            DateTimeKind::Utc => s.push('Z'),
            DateTimeKind::Local => {
                let minutes = local_offset_ticks(n) / TICKS_PER_MINUTE;
                let sign = if minutes < 0 { '-' } else { '+' };
                let m = minutes.abs();
                s.push_str(&format!("{sign}{:02}:{:02}", m / 60, m % 60));
            }
        }
        s
    }

    /// `yyyyMMdd-HHmmss-fff`, the stamp in snapshot file names.
    pub fn file_stamp(self) -> String {
        let n = self.to_naive();
        format!("{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}", n.year(), n.month(), n.day(), n.hour(), n.minute(), n.second(), self.millisecond())
    }

    /// Reads a date the way System.Text.Json does (`yyyy-MM-dd`, then optionally `THH:mm`, `:ss`, a `.`
    /// and up to 16 fraction digits (the first 7 count), then optionally `Z`, `+HH`, `-HH`, `+HH:mm` or
    /// `-HH:mm`). `Z` gives UTC; an offset gives the same instant in the machine's local time, kind local;
    /// no zone gives unspecified. Returns `None` for anything else.
    pub fn parse_iso(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        let digits = |from: usize, n: usize| -> Option<u32> {
            let part = b.get(from..from + n)?;
            part.iter().try_fold(0u32, |acc, &c| c.is_ascii_digit().then(|| acc * 10 + u32::from(c - b'0')))
        };
        if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let year = digits(0, 4)?;
        let month = digits(5, 2)?;
        let day = digits(8, 2)?;
        let date = NaiveDate::from_ymd_opt(year as i32, month, day).filter(|_| year >= 1)?;
        let (mut hour, mut minute, mut second, mut fraction) = (0, 0, 0, 0i64);
        let mut i = 10;
        if i < b.len() {
            if b[i] != b'T' || b.len() < 16 || b[13] != b':' {
                return None;
            }
            hour = digits(11, 2)?;
            minute = digits(14, 2)?;
            i = 16;
            if i < b.len() && b[i] == b':' {
                second = digits(17, 2)?;
                i = 19;
                if i < b.len() && b[i] == b'.' {
                    i += 1;
                    if i >= b.len() {
                        return None;
                    }
                    let start = i;
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    if i - start > 16 {
                        return None;
                    }
                    let mut f = 0i64;
                    for k in 0..7 {
                        f = f * 10 + if start + k < i { i64::from(b[start + k] - b'0') } else { 0 };
                    }
                    fraction = f;
                }
            }
        }
        if hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let local = Self::from_naive(date.and_hms_opt(hour, minute, second)?, DateTimeKind::Unspecified)?.ticks + fraction;
        if i == b.len() {
            return Self::from_ticks(local, DateTimeKind::Unspecified);
        }
        match b[i] {
            b'Z' if i + 1 == b.len() => Self::from_ticks(local, DateTimeKind::Utc),
            sign @ (b'+' | b'-') => {
                let oh = digits(i + 1, 2)?;
                let om = match b.len() - (i + 3) {
                    0 => 0,
                    3 if b[i + 3] == b':' => digits(i + 4, 2)?,
                    _ => return None,
                };
                if om > 59 || oh * 60 + om > 14 * 60 {
                    return None;
                }
                let mut offset = i64::from(oh) * TICKS_PER_HOUR + i64::from(om) * TICKS_PER_MINUTE;
                if sign == b'-' {
                    offset = -offset;
                }
                let utc = local - offset;
                if !(0..=MAX_TICKS).contains(&utc) {
                    return None;
                }
                utc_ticks_to_local(utc)
            }
            _ => None,
        }
    }
}

/// The machine's UTC offset, in ticks, at a local date and time (.NET `TimeZoneInfo.Local.GetUtcOffset`).
/// An ambiguous time (when clocks go back) counts as standard time; a skipped one uses the offset of
/// the same numbers read as UTC.
fn local_offset_ticks(local: NaiveDateTime) -> i64 {
    let secs = match Local.offset_from_local_datetime(&local) {
        LocalResult::Single(o) => o.fix().local_minus_utc(),
        LocalResult::Ambiguous(a, b) => a.fix().local_minus_utc().min(b.fix().local_minus_utc()),
        LocalResult::None => Local.offset_from_utc_datetime(&local).fix().local_minus_utc(),
    };
    i64::from(secs) * TICKS_PER_SECOND
}

fn utc_ticks_to_local(utc: i64) -> Option<DateTime> {
    let n = DateTime { ticks: utc, kind: DateTimeKind::Utc }.to_naive();
    let secs = Local.offset_from_utc_datetime(&n).fix().local_minus_utc();
    let ticks = (utc + i64::from(secs) * TICKS_PER_SECOND).clamp(0, MAX_TICKS);
    DateTime::from_ticks(ticks, DateTimeKind::Local)
}

impl PartialEq for DateTime {
    fn eq(&self, other: &Self) -> bool {
        self.ticks == other.ticks
    }
}
impl Eq for DateTime {}
impl PartialOrd for DateTime {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for DateTime {
    fn cmp(&self, other: &Self) -> Ordering {
        self.ticks.cmp(&other.ticks)
    }
}
impl Hash for DateTime {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.ticks.hash(state);
    }
}

impl Sub for DateTime {
    type Output = TimeSpan;
    /// The difference in ticks; like .NET it ignores the kinds.
    fn sub(self, rhs: DateTime) -> TimeSpan {
        TimeSpan::from_ticks(self.ticks - rhs.ticks)
    }
}

impl fmt::Display for DateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_iso_string())
    }
}

impl Serialize for DateTime {
    /// A JSON string written as is: System.Text.Json writes dates unescaped (`+02:00`, where a `+` in other
    /// strings becomes `\u002B`).
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let raw = serde_json::value::RawValue::from_string(format!("\"{}\"", self.to_iso_string())).map_err(serde::ser::Error::custom)?;
        raw.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for DateTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = DateTime;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an ISO 8601 date and time")
            }
            fn visit_str<E: de::Error>(self, s: &str) -> Result<DateTime, E> {
                DateTime::parse_iso(s).ok_or_else(|| E::custom(format!("not a DateTime: {s:?}")))
            }
        }
        deserializer.deserialize_str(V)
    }
}
