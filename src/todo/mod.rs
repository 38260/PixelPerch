//! The Todo tab: tasks to tick off, some with a day ("pay rent friday"),
//! kept in `data\todos.json`.

pub mod panel;

use serde::{Deserialize, Serialize};

use crate::calendar::dates::Day;
use crate::calendar::words::{self, DAY_MIN};

/// The most tasks there are; more are not taken.
pub const MOST: usize = 300;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    pub text: String,
    /// Minutes of local time since 1970, as in the calendar's reminders.
    pub due: Option<i64>,
    pub done: bool,
    pub added_ms: u64,
}

/// What to do and when; `None` when nothing is typed. With `auto_time` off,
/// the trimmed words stay whole and get no due time. A time that can't be
/// read, or is over, also leaves the words as they are, without a day.
pub fn parse(text: &str, now: i64, auto_time: bool) -> Option<(String, Option<i64>)> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if !auto_time {
        return Some((text.into(), None));
    }
    let today = Day::from_number(now.div_euclid(DAY_MIN));
    Some(match words::read(text, today, now) {
        Ok((what, at)) => (what, Some(at)),
        Err(_) => (text.into(), None),
    })
}

/// A due time typed on its own. Empty clears it; `YYYY-MM-DD HH:MM` works
/// for any valid date, and the calendar's phrases work for upcoming times.
pub fn parse_due(text: &str, now: i64) -> Result<Option<i64>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.get(..5).is_some_and(|start| start.as_bytes()[4] == b'-' && start.as_bytes()[..4].iter().all(u8::is_ascii_digit)) {
        return explicit_due(text).map(Some).ok_or(());
    }
    let today = Day::from_number(now.div_euclid(DAY_MIN));
    words::read_time_only(text, today, now).map(Some).map_err(|_| ())
}

fn explicit_due(text: &str) -> Option<i64> {
    let mut pieces = text.split_whitespace();
    let (date, time) = (pieces.next()?, pieces.next()?);
    if pieces.next().is_some() {
        return None;
    }
    let date: Vec<&str> = date.split('-').collect();
    let time: Vec<&str> = time.split(':').collect();
    if date.len() != 3 || time.len() != 2 || date[0].len() != 4 || date[1].len() != 2 || date[2].len() != 2 || time[0].is_empty() || time[0].len() > 2 || time[1].len() != 2 || !date.iter().chain(&time).all(|part| part.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    let (year, month, day): (i32, u8, u8) = (date[0].parse().ok()?, date[1].parse().ok()?, date[2].parse().ok()?);
    let (hour, minute): (u16, u16) = (time[0].parse().ok()?, time[1].parse().ok()?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1700..=2500).contains(&year) || day == 0 || day > days || hour >= 24 || minute >= 60 {
        return None;
    }
    let date = Day { year, month, day };
    Some(date.number() * DAY_MIN + i64::from(hour) * 60 + i64::from(minute))
}

/// The stable form used when a due time is opened for editing.
pub fn format_due(at: i64) -> String {
    let day = Day::from_number(at.div_euclid(DAY_MIN));
    let minute = at.rem_euclid(DAY_MIN);
    format!("{:04}-{:02}-{:02} {:02}:{:02}", day.year, day.month, day.day, minute / 60, minute % 60)
}

/// Open tasks first: those with a day by their time, then the newest. Done
/// ones after, the newest first.
pub fn ordered(list: &[Todo]) -> Vec<Todo> {
    let mut out = list.to_vec();
    // Open before done, dated before undated, then by time or newest.
    out.sort_by_key(|t| (t.done, t.done || t.due.is_none(), if t.done { 0 } else { t.due.unwrap_or(0) }, std::cmp::Reverse(t.added_ms)));
    out
}

/// Still open, and its time is over.
pub fn overdue(t: &Todo, now: i64) -> bool {
    !t.done && t.due.is_some_and(|d| d < now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::words::Why;

    /// A Monday, 14:05.
    const TODAY: Day = Day { year: 2026, month: 12, day: 7 };

    fn now() -> i64 {
        TODAY.number() * DAY_MIN + 14 * 60 + 5
    }

    fn task(text: &str, due: Option<i64>, done: bool, added_ms: u64) -> Todo {
        Todo { text: text.into(), due, done, added_ms }
    }

    #[test]
    fn a_task_with_a_day_gets_that_day() {
        let (what, due) = parse("pay rent friday", now(), true).unwrap();
        assert_eq!(what, "Pay rent");
        assert_eq!(due.map(|d| d.div_euclid(DAY_MIN) - TODAY.number()), Some(4));
    }

    #[test]
    fn a_task_without_a_time_has_no_date() {
        assert_eq!(parse("  buy milk ", now(), true), Some(("buy milk".into(), None)));
        assert_eq!(parse("   ", now(), true), None);
        assert_eq!(parse("   ", now(), false), None);
    }

    #[test]
    fn a_time_that_is_over_keeps_the_words_without_a_date() {
        let text = "report today 9am";
        assert_eq!(words::read(text, TODAY, now()), Err(Why::Past));
        assert_eq!(parse(text, now(), true), Some((text.into(), None)));
    }

    #[test]
    fn turning_time_recognition_off_keeps_the_whole_task_without_a_date() {
        assert_eq!(parse("  pay rent friday ", now(), false), Some(("pay rent friday".into(), None)));
        assert_eq!(parse("report today 9am", now(), false), Some(("report today 9am".into(), None)));
        let (what, due) = parse("pay rent friday", now(), true).unwrap();
        assert_eq!(what, "Pay rent");
        assert!(due.is_some());
    }

    #[test]
    fn a_due_time_can_be_typed_cleared_or_left_invalid() {
        let at = Day { year: 2026, month: 12, day: 31 }.number() * DAY_MIN + 15 * 60;
        assert_eq!(format_due(at), "2026-12-31 15:00");
        assert_eq!(parse_due(" 2026-12-31 15:00 ", now()), Ok(Some(at)));
        assert_eq!(parse_due("  ", now()), Ok(None));
        assert_eq!(parse_due("2026-02-30 15:00", now()), Err(()));
        assert_eq!(parse_due("2026-12-31 25:00", now()), Err(()));

        crate::i18n::set(crate::i18n::Lang::En);
        assert_eq!(parse_due("tomorrow 15:00", now()), Ok(Some((TODAY.number() + 1) * DAY_MIN + 15 * 60)));
        assert_eq!(parse_due("tomorrow 25:00", now()), Err(()));
        assert_eq!(parse_due("tomorrow buy milk 15:00", now()), Err(()));
        assert_eq!(parse_due("not a time", now()), Err(()));
        for text in ["24小时后", "in 24 hours", "in 24h"] {
            assert_eq!(parse_due(text, now()), Ok(Some(now() + DAY_MIN)), "{text}");
        }
        assert_eq!(parse_due("in 3 days", now()), Ok(Some((TODAY.number() + 3) * DAY_MIN + 9 * 60)));
    }

    #[test]
    fn open_tasks_come_first_dated_by_day_then_the_newest() {
        let list = [
            task("done old", None, true, 1),
            task("undated old", None, false, 2),
            task("friday", Some(now() + 4 * DAY_MIN), false, 3),
            task("done new", Some(now()), true, 4),
            task("undated new", None, false, 5),
            task("tomorrow", Some(now() + DAY_MIN), false, 6),
        ];
        let names: Vec<String> = ordered(&list).into_iter().map(|t| t.text).collect();
        assert_eq!(names, ["tomorrow", "friday", "undated new", "undated old", "done new", "done old"]);
    }

    #[test]
    fn only_open_tasks_past_their_time_are_overdue() {
        assert!(overdue(&task("late", Some(now() - 1), false, 0), now()));
        assert!(!overdue(&task("late but done", Some(now() - 1), true, 0), now()));
        assert!(!overdue(&task("later", Some(now() + 1), false, 0), now()));
        assert!(!overdue(&task("whenever", None, false, 0), now()));
    }
}
