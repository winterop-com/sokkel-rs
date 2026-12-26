//! When recurring jobs run: a fixed interval, or a cron expression.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike, Utc};

use crate::Error;

/// When a recurring job runs, in UTC.
///
/// - [`Schedule::every`]: at whole multiples of an interval since the Unix
///   epoch. Thus `every(1 hour)` runs on the hour, and every process
///   agrees on the times.
/// - [`Schedule::cron`]: a five-field cron expression.
///
/// ```
/// use chrono::{TimeZone, Utc};
/// use sokkel_jobs::Schedule;
/// use std::time::Duration;
///
/// let at = Utc.with_ymd_and_hms(2026, 3, 14, 9, 26, 53).unwrap();
///
/// let hourly = Schedule::every(Duration::from_secs(3600));
/// assert_eq!(hourly.next_after(at), Some(Utc.with_ymd_and_hms(2026, 3, 14, 10, 0, 0).unwrap()));
///
/// let nightly = Schedule::cron("30 3 * * *")?;
/// assert_eq!(nightly.next_after(at), Some(Utc.with_ymd_and_hms(2026, 3, 15, 3, 30, 0).unwrap()));
/// # Ok::<(), sokkel_jobs::Error>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    timing: Timing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Timing {
    /// Milliseconds, at least one.
    Every(u64),
    Cron(Cron),
}

impl Schedule {
    /// Run at every whole multiple of `interval` since the Unix epoch.
    /// An interval under a millisecond counts as one millisecond.
    ///
    /// ```
    /// use chrono::{TimeZone, Utc};
    /// use sokkel_jobs::Schedule;
    /// use std::time::Duration;
    ///
    /// let every_15_min = Schedule::every(Duration::from_secs(15 * 60));
    /// let at = Utc.with_ymd_and_hms(2026, 1, 1, 12, 15, 0).unwrap();
    /// // Strictly after: a run at 12:15 is followed by one at 12:30.
    /// assert_eq!(every_15_min.next_after(at), Some(Utc.with_ymd_and_hms(2026, 1, 1, 12, 30, 0).unwrap()));
    /// assert_eq!(every_15_min.to_string(), "every 900s");
    /// ```
    pub fn every(interval: Duration) -> Schedule {
        let millis = u64::try_from(interval.as_millis())
            .unwrap_or(u64::MAX)
            .max(1);
        Schedule {
            timing: Timing::Every(millis),
        }
    }

    /// Run when a cron expression matches, in UTC.
    ///
    /// The five fields are:
    ///
    /// - minute (0-59)
    /// - hour (0-23)
    /// - day of the month (1-31)
    /// - month (1-12)
    /// - day of the week (0-7, where 0 and 7 are Sunday)
    ///
    /// Each field is `*`, a number, a range `a-b`, a step `*/n` or
    /// `a-b/n`, or a list of those separated by commas. If both the day of
    /// the month and the day of the week are restricted, one match is
    /// sufficient, as in Vixie cron. `@hourly`, `@daily`, `@weekly`,
    /// `@monthly` and `@yearly` are also accepted. Names of months and
    /// days are not.
    ///
    /// ```
    /// use chrono::{TimeZone, Utc};
    /// use sokkel_jobs::Schedule;
    ///
    /// // On the hour and the half hour, 08:00 to 17:30, Monday to Friday.
    /// let s = Schedule::cron("0,30 8-17 * * 1-5")?;
    /// let friday_evening = Utc.with_ymd_and_hms(2026, 3, 13, 17, 45, 0).unwrap();
    /// assert_eq!(s.next_after(friday_evening), Some(Utc.with_ymd_and_hms(2026, 3, 16, 8, 0, 0).unwrap()));
    ///
    /// assert!(Schedule::cron("0 0 * *").is_err());
    /// assert!(Schedule::cron("@daily").is_ok());
    /// # Ok::<(), sokkel_jobs::Error>(())
    /// ```
    pub fn cron(expression: &str) -> Result<Schedule, Error> {
        Ok(Schedule {
            timing: Timing::Cron(Cron::parse(expression).map_err(|reason| Error::Schedule {
                spec: expression.to_owned(),
                reason,
            })?),
        })
    }

    /// The first run strictly after `after`. `None` if there is none
    /// within the next five years. An example is a cron date that never
    /// comes, such as the 30th of February.
    pub fn next_after(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        match &self.timing {
            Timing::Every(millis) => {
                let millis = i64::try_from(*millis).ok()?;
                let slot = after.timestamp_millis().div_euclid(millis).checked_add(1)?;
                DateTime::from_timestamp_millis(slot.checked_mul(millis)?)
            }
            Timing::Cron(cron) => cron.next_after(after),
        }
    }
}

/// How a schedule is stored: `every <n>s`, `every <n>ms` or
/// `cron <expression>`. [`FromStr`] reads it back.
///
/// ```
/// use sokkel_jobs::Schedule;
///
/// let s: Schedule = "cron 0 3 * * *".parse()?;
/// assert_eq!(s, Schedule::cron("0 3 * * *")?);
/// assert_eq!("every 250ms".parse::<Schedule>()?.to_string(), "every 250ms");
/// # Ok::<(), sokkel_jobs::Error>(())
/// ```
impl fmt::Display for Schedule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.timing {
            Timing::Every(millis) if millis % 1000 == 0 => write!(f, "every {}s", millis / 1000),
            Timing::Every(millis) => write!(f, "every {millis}ms"),
            Timing::Cron(cron) => write!(f, "cron {}", cron.source),
        }
    }
}

impl FromStr for Schedule {
    type Err = Error;

    fn from_str(spec: &str) -> Result<Self, Self::Err> {
        let invalid = |reason: &str| Error::Schedule {
            spec: spec.to_owned(),
            reason: reason.to_owned(),
        };
        if let Some(expression) = spec.strip_prefix("cron ") {
            return Schedule::cron(expression.trim());
        }
        let every = spec
            .strip_prefix("every ")
            .ok_or_else(|| invalid("expected `every <n>s`, `every <n>ms` or `cron <expression>`"))?
            .trim();
        let (number, unit) = if let Some(n) = every.strip_suffix("ms") {
            (n, 1)
        } else if let Some(n) = every.strip_suffix('s') {
            (n, 1000)
        } else {
            return Err(invalid("an interval ends in `s` or `ms`"));
        };
        let n: u64 = number
            .parse()
            .map_err(|_| invalid("an interval is a whole number"))?;
        Ok(Schedule::every(Duration::from_millis(
            n.saturating_mul(unit),
        )))
    }
}

/// A parsed five-field cron expression: each field a bit set.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Cron {
    source: String,
    minutes: u64,
    hours: u64,
    days: u64,
    months: u64,
    weekdays: u64,
    /// Whether the day-of-month field is `*` (or `*/n`).
    days_any: bool,
    /// Whether the day-of-week field is `*` (or `*/n`).
    weekdays_any: bool,
}

impl Cron {
    fn parse(expression: &str) -> Result<Cron, String> {
        let source = expression.trim();
        let expanded = match source {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        let fields: Vec<&str> = expanded.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields.as_slice() else {
            return Err(format!(
                "expected five fields (minute hour day month weekday), found {}",
                fields.len()
            ));
        };
        let mut weekdays = field(weekday, "weekday", 0, 7)?;
        // 7 is Sunday too.
        if weekdays & (1 << 7) != 0 {
            weekdays |= 1;
        }
        let cron = Cron {
            source: source.to_owned(),
            minutes: field(minute, "minute", 0, 59)?,
            hours: field(hour, "hour", 0, 23)?,
            days: field(day, "day", 1, 31)?,
            months: field(month, "month", 1, 12)?,
            weekdays,
            days_any: day.starts_with('*'),
            weekdays_any: weekday.starts_with('*'),
        };
        Ok(cron)
    }

    fn day_matches(&self, date: NaiveDate) -> bool {
        let day = self.days & (1 << date.day()) != 0;
        let weekday = self.weekdays & (1 << date.weekday().num_days_from_sunday()) != 0;
        match (self.days_any, self.weekdays_any) {
            (false, false) => day || weekday,
            _ => day && weekday,
        }
    }

    fn next_after(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        // The next whole minute after `after`.
        let mut t = after
            .with_second(0)?
            .with_nanosecond(0)?
            .checked_add_signed(chrono::Duration::minutes(1))?;
        let limit = after.year() + 5;
        while t.year() <= limit {
            if self.months & (1 << t.month()) == 0 {
                let (year, month) = if t.month() == 12 {
                    (t.year() + 1, 1)
                } else {
                    (t.year(), t.month() + 1)
                };
                t = Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0).single()?;
            } else if !self.day_matches(t.date_naive()) {
                let next = t.date_naive().succ_opt()?;
                t = Utc.from_utc_datetime(&next.and_hms_opt(0, 0, 0)?);
            } else if self.hours & (1 << t.hour()) == 0 {
                t = t
                    .with_minute(0)?
                    .checked_add_signed(chrono::Duration::hours(1))?;
            } else if self.minutes & (1 << t.minute()) == 0 {
                t = t.checked_add_signed(chrono::Duration::minutes(1))?;
            } else {
                return Some(t);
            }
        }
        None
    }
}

/// One cron field as a bit set of the values it matches.
fn field(text: &str, name: &str, min: u32, max: u32) -> Result<u64, String> {
    let mut bits = 0u64;
    for part in text.split(',') {
        let stepped = part.contains('/');
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => {
                let step: u32 = step
                    .parse()
                    .map_err(|_| format!("{name} step `{step}` is not a number"))?;
                if step == 0 {
                    return Err(format!("{name} step must be at least 1"));
                }
                (range, step)
            }
            None => (part, 1),
        };
        let (low, high) = if range == "*" {
            (min, max)
        } else if let Some((low, high)) = range.split_once('-') {
            (number(low, name, min, max)?, number(high, name, min, max)?)
        } else {
            let value = number(range, name, min, max)?;
            // `5/15` means from 5 to the end, every 15.
            (value, if stepped { max } else { value })
        };
        if low > high {
            return Err(format!("{name} range {low}-{high} runs backwards"));
        }
        let mut value = Some(low);
        while let Some(v) = value.filter(|v| *v <= high) {
            bits |= 1 << v;
            value = v.checked_add(step);
        }
    }
    Ok(bits)
}

fn number(text: &str, name: &str, min: u32, max: u32) -> Result<u32, String> {
    let value: u32 = text
        .parse()
        .map_err(|_| format!("{name} `{text}` is not a number"))?;
    if value < min || value > max {
        return Err(format!("{name} {value} is out of range {min}-{max}"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    fn next(expr: &str, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        Schedule::cron(expr).unwrap().next_after(after)
    }

    #[test]
    fn cron_steps_ranges_and_lists() {
        let t = at(2026, 1, 1, 0, 7);
        assert_eq!(next("*/15 * * * *", t), Some(at(2026, 1, 1, 0, 15)));
        assert_eq!(next("5/20 * * * *", t), Some(at(2026, 1, 1, 0, 25)));
        assert_eq!(next("5/1 * * * *", t), Some(at(2026, 1, 1, 0, 8)));
        assert_eq!(next("0 9-11/2 * * *", t), Some(at(2026, 1, 1, 9, 0)));
        assert_eq!(next("1,2,3 * * * *", t), Some(at(2026, 1, 1, 1, 1)));
        assert_eq!(next("* * * * *", t), Some(at(2026, 1, 1, 0, 8)));
        // A step past the range matches only the start.
        assert_eq!(next("0 0 */4294967295 * *", t), Some(at(2026, 2, 1, 0, 0)));
    }

    #[test]
    fn cron_crosses_months_and_years() {
        assert_eq!(
            next("0 0 1 * *", at(2026, 12, 15, 0, 0)),
            Some(at(2027, 1, 1, 0, 0))
        );
        assert_eq!(
            next("0 0 29 2 *", at(2026, 3, 1, 0, 0)),
            Some(at(2028, 2, 29, 0, 0))
        );
        assert_eq!(next("0 0 30 2 *", at(2026, 3, 1, 0, 0)), None);
        assert_eq!(
            next("@yearly", at(2026, 6, 1, 0, 0)),
            Some(at(2027, 1, 1, 0, 0))
        );
    }

    #[test]
    fn cron_days_of_week_and_month() {
        // 2026-03-13 is a Friday.
        assert_eq!(
            next("0 12 * * 0", at(2026, 3, 13, 0, 0)),
            Some(at(2026, 3, 15, 12, 0))
        );
        assert_eq!(
            next("0 12 * * 7", at(2026, 3, 13, 0, 0)),
            Some(at(2026, 3, 15, 12, 0))
        );
        // Both restricted: the 20th or any Monday, whichever comes first.
        assert_eq!(
            next("0 0 20 * 1", at(2026, 3, 13, 0, 0)),
            Some(at(2026, 3, 16, 0, 0))
        );
    }

    #[test]
    fn cron_refuses_what_it_cannot_read() {
        for bad in [
            "",
            "* * * *",
            "60 * * * *",
            "* 24 * * *",
            "* * 0 * *",
            "* * * 13 *",
            "* * * * 8",
            "*/0 * * * *",
            "5-1 * * * *",
            "jan * * * *",
            "* * 32/1 * *",
        ] {
            assert!(Schedule::cron(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn intervals_align_to_the_epoch_and_round_trip() {
        let s = Schedule::every(Duration::from_millis(1500));
        let t = DateTime::from_timestamp_millis(10_000).unwrap();
        assert_eq!(s.next_after(t).unwrap().timestamp_millis(), 10_500);
        assert_eq!(s.to_string().parse::<Schedule>().unwrap(), s);
        assert_eq!(Schedule::every(Duration::ZERO).to_string(), "every 1ms");
        assert!("every 5m".parse::<Schedule>().is_err());
        assert!("hourly".parse::<Schedule>().is_err());
    }
}
