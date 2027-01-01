//! Interface language, plural forms and localized numbers and dates.

pub mod book;
#[cfg(test)]
mod checks;
use book as tr;
use jiff::civil::Date;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static RUSSIAN: AtomicBool = AtomicBool::new(false);

thread_local! {
    static LOCAL: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Project one synchronous batch of events in the connected window's
/// language. Different engines and parallel tests have independent scopes.
pub fn using<T>(russian: bool, show: impl FnOnce() -> T) -> T {
    struct Restore(Option<bool>);
    impl Drop for Restore {
        fn drop(&mut self) {
            LOCAL.set(self.0);
        }
    }
    let _scope = Restore(LOCAL.replace(Some(russian)));
    show()
}

/// Match a language subtag or a POSIX locale. A different first
/// preference always falls back to English.
pub fn speak(locale: &str) {
    let language = locale
        .trim()
        .split(['-', '_', '.', '@'])
        .next()
        .unwrap_or("");
    let ru = language.eq_ignore_ascii_case("ru");
    #[cfg(test)]
    LOCAL.set(Some(ru));
    #[cfg(not(test))]
    RUSSIAN.store(ru, Relaxed);
}

pub fn is_russian() -> bool {
    LOCAL.get().unwrap_or_else(|| RUSSIAN.load(Relaxed))
}

fn t<'a>(en: &'a str, ru: &'a str) -> &'a str {
    if is_russian() { ru } else { en }
}

/// With a number in place of `{}`. English: one, many; Russian: one, two, five.
fn n(count: u64, en: [&str; 2], ru: [&str; 3]) -> String {
    let form = if is_russian() {
        ru[match (count % 100, count % 10) {
            (11..=19, _) => 2,
            (_, 1) => 0,
            (_, 2..=4) => 1,
            _ => 2,
        }]
    } else {
        en[(count != 1) as usize]
    };
    form.replace("{}", &count.to_string())
}

/// Context sizes in the composer and in compaction notes. Round half up,
/// including counts too large for a floating point mantissa.
pub fn tokens(count: u64) -> String {
    if count < 1_000_000 {
        return format!("{}{}", (count + 500) / 1000, tr::THOUSAND_ABBR.get());
    }
    let tenths = count / 100_000 + u64::from(count % 100_000 >= 50_000);
    let whole = tenths / 10;
    let unit = tr::MILLION_ABBR.get();
    match tenths % 10 {
        0 => format!("{whole}{unit}"),
        part => format!("{whole}{}{part}{unit}", tr::DECIMAL_SEPARATOR.get()),
    }
}

/// How long ago, as short as a row of the list needs it.
pub fn ago(at: talk::Time, now: talk::Time) -> String {
    let minutes = now.saturating_sub(at) / 60_000;
    if minutes < 60 {
        return match minutes {
            0 => tr::NOW.get().into(),
            _ => format!("{minutes}{}", tr::MINUTE_ABBR.get()),
        };
    }
    // Yesterday ends at midnight, not a day after.
    let date = |at: talk::Time| {
        let at = jiff::Timestamp::from_millisecond(at as i64).unwrap_or_default();
        at.to_zoned_datetime(jiff::tz::TimeZone::system()).date()
    };
    let (then, today) = (date(at), date(now));
    match (today - then).get_days() {
        ..1 => format!("{}{}", minutes / 60, tr::HOUR_ABBR.get()),
        1 => tr::YESTERDAY_LOWER.get().into(),
        days @ 2..7 => format!("{days}{}", tr::DAY_ABBR.get()),
        _ => day(then),
    }
}

/// A date without its year.
pub fn day(date: Date) -> String {
    format!("{} {}", date.day(), month(date.month()))
}

fn month(n: i8) -> &'static str {
    tr::MONTHS[n as usize - 1].get()
}

fn seconds(s: u64) -> String {
    format!("{s}{}", tr::SECOND_ABBR.get())
}

fn minutes(m: u64) -> String {
    format!("{m}{}", tr::MINUTE_ABBR.get())
}

fn hours(h: u64) -> String {
    format!("{h}{}", tr::HOUR_ABBR.get())
}

/// How long something took: “2m 5s”.
pub fn took(ms: u64) -> String {
    let s = (ms + 500) / 1000;
    match s {
        0 => tr::LESS_THAN_SECOND.get().to_owned(),
        1..60 => seconds(s),
        60..3600 if s.is_multiple_of(60) => minutes(s / 60),
        60..3600 => format!("{} {}", minutes(s / 60), seconds(s % 60)),
        _ if (s / 60).is_multiple_of(60) => hours(s / 3600),
        _ => format!("{} {}", hours(s / 3600), minutes(s / 60 % 60)),
    }
}

/// A clock that runs: no seconds after ten minutes.
pub fn running(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => seconds(s),
        60..600 if !s.is_multiple_of(60) => format!("{} {}", minutes(s / 60), seconds(s % 60)),
        60..3600 => minutes(s / 60),
        _ if (s / 60).is_multiple_of(60) => hours(s / 3600),
        _ => format!("{} {}", hours(s / 3600), minutes(s / 60 % 60)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_times_in_both_languages() {
        let edits = |count| tr::EDITS_COUNT.show(count);
        assert_eq!([1, 2, 21].map(edits), ["1 edit", "2 edits", "21 edits"]);
        assert_eq!(
            [400, 13_000, 125_000, 3_840_000, 7_200_000].map(took),
            ["less than a second", "13s", "2m 5s", "1h 4m", "2h"]
        );
        assert_eq!(
            [900, 59_999, 125_000, 660_500, 3_840_000].map(running),
            ["0s", "59s", "2m 5s", "11m", "1h 4m"]
        );
        speak("ru_RU.UTF-8");
        assert_eq!(
            [1, 2, 5, 11, 21, 112].map(edits),
            [
                "1 правка",
                "2 правки",
                "5 правок",
                "11 правок",
                "21 правка",
                "112 правок"
            ]
        );
        assert_eq!(took(125_000), "2 мин 5 с");
        speak("en_US");
        assert_eq!(tr::STOP.get(), "Stop");
    }
}
