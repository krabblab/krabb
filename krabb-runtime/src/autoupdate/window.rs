//! The maintenance window scheduled updates run in, as local times in a timezone.

use jiff::{Timestamp, civil::Date, tz::TimeZone};

/// A daily span of local time, such as `03:00-05:00`, which may cross midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Window {
    start: (i8, i8),
    end: (i8, i8),
}

impl Window {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let invalid = || format!("Update window {text} is not a span such as 03:00-05:00.");

        let (start, end) = text.split_once('-').ok_or_else(invalid)?;
        let start = clock(start.trim()).ok_or_else(invalid)?;
        let end = clock(end.trim()).ok_or_else(invalid)?;

        if start == end {
            return Err(format!(
                "Update window {text} is empty, so give it an end later than its start."
            ));
        }

        Ok(Self { start, end })
    }

    /// The start and end of the window AT falls in, if it falls in one.
    pub(crate) fn around(&self, at: Timestamp, zone: &TimeZone) -> Option<(Timestamp, Timestamp)> {
        let today = at.to_zoned_datetime(zone.clone()).date();

        // A window crossing midnight that opened yesterday still holds the small hours.
        [today.yesterday().ok(), Some(today)]
            .into_iter()
            .flatten()
            .filter_map(|date| self.on(date, zone))
            .find(|(start, end)| *start <= at && at < *end)
    }

    /// When the first window starting after AT opens.
    pub(crate) fn next(&self, at: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let mut date = at.to_zoned_datetime(zone.clone()).date();

        for _ in 0..3 {
            if let Some((start, _)) = self.on(date, zone).filter(|(start, _)| *start > at) {
                return Some(start);
            }

            date = date.tomorrow().ok()?;
        }

        None
    }

    /// The window opening on DATE. A start in an hour daylight saving skips opens when the clock
    /// resumes, and a repeated hour opens the first time it comes, as jiff resolves them.
    fn on(&self, date: Date, zone: &TimeZone) -> Option<(Timestamp, Timestamp)> {
        let overnight = self.end <= self.start;
        let last = if overnight { date.tomorrow().ok()? } else { date };

        let start =
            zone.to_zoned_datetime(date.at(self.start.0, self.start.1, 0, 0)).ok()?.timestamp();
        let end = zone.to_zoned_datetime(last.at(self.end.0, self.end.1, 0, 0)).ok()?.timestamp();

        (start < end).then_some((start, end))
    }
}

fn clock(text: &str) -> Option<(i8, i8)> {
    let (hour, minute) = text.split_once(':')?;

    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }

    let hour = hour.parse::<i8>().ok().filter(|hour| (0..24).contains(hour))?;
    let minute = minute.parse::<i8>().ok().filter(|minute| (0..60).contains(minute))?;

    Some((hour, minute))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rome() -> TimeZone {
        TimeZone::get("Europe/Rome").unwrap()
    }

    fn at(text: &str) -> Timestamp {
        text.parse::<jiff::civil::DateTime>()
            .unwrap()
            .to_zoned_datetime(rome())
            .unwrap()
            .timestamp()
    }

    #[test]
    fn a_window_is_two_clock_times() {
        assert!(Window::parse("03:00-05:00").is_ok());
        assert!(Window::parse("23:30 - 01:00").is_ok());

        for invalid in ["3:00-5:00", "03:00", "25:00-26:00", "03:60-04:00", "04:00-04:00"] {
            assert!(Window::parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn a_window_holds_its_own_times_only() {
        let window = Window::parse("03:00-05:00").unwrap();

        assert!(window.around(at("2026-06-01T03:00"), &rome()).is_some());
        assert!(window.around(at("2026-06-01T04:59"), &rome()).is_some());
        assert!(window.around(at("2026-06-01T05:00"), &rome()).is_none());
        assert_eq!(window.next(at("2026-06-01T05:00"), &rome()), Some(at("2026-06-02T03:00")));
        assert_eq!(window.next(at("2026-06-01T02:00"), &rome()), Some(at("2026-06-01T03:00")));
    }

    #[test]
    fn a_window_crossing_midnight_holds_the_small_hours() {
        let window = Window::parse("23:00-01:00").unwrap();
        let (start, end) = window.around(at("2026-06-02T00:30"), &rome()).unwrap();

        assert_eq!((start, end), (at("2026-06-01T23:00"), at("2026-06-02T01:00")));
        assert!(window.around(at("2026-06-02T01:30"), &rome()).is_none());
    }

    #[test]
    fn a_start_daylight_saving_skips_opens_when_the_clock_resumes() {
        let window = Window::parse("02:30-04:00").unwrap();

        // Rome skips 02:00-03:00 on 29 March 2026, so 02:30 never happens that night.
        let (start, _) = window.around(at("2026-03-29T03:45"), &rome()).unwrap();

        assert_eq!(start, at("2026-03-29T03:30"));
    }

    #[test]
    fn a_repeated_hour_opens_the_window_once() {
        let window = Window::parse("02:30-02:45").unwrap();

        // Rome repeats 02:00-03:00 on 25 October 2026; the window opens the first time.
        let first = at("2026-10-25T02:30");
        let (start, end) = window.around(first, &rome()).unwrap();

        assert_eq!(start, first);
        assert_eq!(end.as_second() - start.as_second(), 15 * 60);
        assert_eq!(window.next(first, &rome()), Some(at("2026-10-26T02:30")));
    }
}
