//! Opening hours: from a sign to OpenStreetMap's notation, and comparing the two.
//!
//! Only the ordinary part of the notation is understood: weekdays, clock times, public holidays
//! and Polish trading Sundays. Anything else is left for the mapper to compare.

use osm_companion_api::{Day, Fact, HoursRule, Interval};

const WEEK: [Day; 7] = [
    Day::Mo,
    Day::Tu,
    Day::We,
    Day::Th,
    Day::Fr,
    Day::Sa,
    Day::Su,
];
/// How mappers in Warsaw write hours for the few Sundays on which shops may open.
const TRADING: &str = "\"tylko niedziele handlowe\"";
const DAY: u16 = 24 * 60;

/// Open periods of a day in minutes. A period past midnight ends after 24 hours.
type Times = Vec<(u16, u16)>;

/// An ordinary week.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Schedule {
    /// From Monday. A day that is not mentioned is closed.
    week: [Times; 7],
    /// None if nothing is said about them.
    trading_sundays: Option<Times>,
    holidays: Option<Times>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Comparison {
    /// The tag already says what the sign says.
    Same,
    /// The tag should become this.
    Different(String),
    /// The tag uses notation we do not understand. This is what the sign alone says.
    Unclear(String),
}

/// Compares the hours of a fact with the current tag. None if they cannot be written down.
pub fn compare_fact(fact: &Fact, tag: Option<&str>) -> Option<Comparison> {
    let sign = fact.hours.as_deref()?;
    if fact.days_guessed
        && let Some(current) = tag.and_then(read)
    {
        return compare_times(sign, current);
    }
    compare(sign, tag)
}

/// Compares a sign without days. The map knows better than a guess on which days a place is open.
fn compare_times(sign: &[HoursRule], current: Schedule) -> Option<Comparison> {
    let guess = from_sign(sign)?;
    let mut on_sign = guess.week.iter().filter(|times| !times.is_empty());
    let times = on_sign.next()?;
    if !on_sign.all(|other| other == times) {
        return compare(sign, Some(&write(&current)));
    }
    if current.week.contains(times) {
        return Some(Comparison::Same);
    }
    let mut open = current.week.iter().filter(|times| !times.is_empty());
    let first = open.next();
    let is_uniform = first.is_some() && open.all(|other| Some(other) == first);
    let mut wanted = current.clone();
    // Without one time for all days, only the guessed days change.
    let days = if is_uniform { &current } else { &guess };
    for (day, known) in wanted.week.iter_mut().zip(&days.week) {
        if !known.is_empty() {
            day.clone_from(times);
        }
    }
    Some(Comparison::Different(write(&wanted)))
}

/// Compares a sign with the current tag. None if the sign's hours cannot be written down.
fn compare(sign: &[HoursRule], tag: Option<&str>) -> Option<Comparison> {
    let mut wanted = from_sign(sign)?;
    let Some(tag) = tag else {
        return Some(Comparison::Different(write(&wanted)));
    };
    let Some(current) = read(tag) else {
        return Some(Comparison::Unclear(write(&wanted)));
    };
    // The sign's silence is no reason to remove something.
    if wanted.holidays.is_none() {
        wanted.holidays.clone_from(&current.holidays);
    }
    let says_sunday = sign.iter().any(|rule| rule.days.contains(&Day::Su));
    if wanted.trading_sundays.is_none() && !says_sunday && current.week[6].is_empty() {
        wanted.trading_sundays.clone_from(&current.trading_sundays);
    }
    if wanted == current {
        Some(Comparison::Same)
    } else {
        Some(Comparison::Different(write(&wanted)))
    }
}

/// A tag's hours as a sign would show them: only days on which the place is open, and holidays if
/// it says something about them. None if they are written in an unusual way.
pub fn as_on_sign(tag: &str) -> Option<Vec<HoursRule>> {
    let schedule = read(tag)?;
    let rule = |day: Day, times: &Times| HoursRule {
        days: vec![day],
        closed: times.is_empty(),
        intervals: times
            .iter()
            .map(|(open, close)| Interval {
                open: clock(*open),
                close: clock(*close),
            })
            .collect(),
    };
    let mut rules: Vec<HoursRule> = Vec::new();
    for (day, times) in WEEK.into_iter().zip(&schedule.week) {
        if times.is_empty() {
            continue;
        }
        let new = rule(day, times);
        match rules.last_mut() {
            Some(last)
                if last.intervals == new.intervals
                    && last.days.last().map(|last| index(*last).map(|n| n + 1))
                        == Some(index(day)) =>
            {
                last.days.push(day);
            }
            _ => rules.push(new),
        }
    }
    let special = [
        (Day::TradingSu, &schedule.trading_sundays),
        (Day::Ph, &schedule.holidays),
    ];
    for (day, times) in special {
        rules.extend(times.as_ref().map(|times| rule(day, times)));
    }
    Some(rules)
}

/// Whether OpenStreetMap's tools could read this value.
pub fn is_valid(value: &str) -> bool {
    read(value).is_some() || opening_hours_syntax::parse(value).is_ok()
}

fn minutes(time: &str) -> Option<u16> {
    let (hours, minutes) = time.split_once(':')?;
    if hours.len() != 2 || minutes.len() != 2 {
        return None;
    }
    let (hours, minutes): (u16, u16) = (hours.parse().ok()?, minutes.parse().ok()?);
    (minutes < 60 && hours * 60 + minutes <= DAY).then_some(hours * 60 + minutes)
}

fn period(open: &str, close: &str) -> Option<(u16, u16)> {
    let (open, close) = (minutes(open)?, minutes(close)?);
    if open == DAY || open == close {
        return None;
    }
    Some((open, if close < open { close + DAY } else { close }))
}

/// Sorted. None if two periods overlap.
fn tidy(mut times: Times) -> Option<Times> {
    times.sort_unstable();
    let apart = times.windows(2).all(|pair| pair[0].1 <= pair[1].0);
    apart.then(|| merged(times))
}

/// Sorted, with periods that touch or overlap joined into one.
fn merged(mut times: Times) -> Times {
    times.sort_unstable();
    let mut all = Times::new();
    for (open, close) in times {
        match all.last_mut() {
            Some((_, last)) if open <= *last => *last = close.max(*last),
            _ => all.push((open, close)),
        }
    }
    all
}

fn from_sign(rules: &[HoursRule]) -> Option<Schedule> {
    let mut schedule = Schedule::default();
    let mut seen = Vec::new();
    for rule in rules {
        let times = rule
            .intervals
            .iter()
            .map(|Interval { open, close }| period(open, close))
            .collect::<Option<Times>>()?;
        if rule.closed != times.is_empty() {
            return None;
        }
        let times = tidy(times)?;
        for &day in &rule.days {
            if seen.contains(&day) {
                return None;
            }
            seen.push(day);
            match day {
                Day::Ph => schedule.holidays = Some(times.clone()),
                Day::TradingSu => schedule.trading_sundays = Some(times.clone()),
                _ => schedule.week[index(day)?].clone_from(&times),
            }
        }
    }
    (!seen.is_empty()).then_some(schedule)
}

fn index(day: Day) -> Option<usize> {
    WEEK.iter().position(|known| *known == day)
}

fn day(name: &str) -> Option<usize> {
    WEEK.iter().position(|day| day.as_str() == name)
}

/// Reads the ordinary part of the notation. None for anything else.
fn read(value: &str) -> Option<Schedule> {
    let mut schedule = Schedule::default();
    if value.trim() == "24/7" {
        schedule.week = std::array::from_fn(|_| vec![(0, DAY)]);
        return Some(schedule);
    }
    for (replaces, rule) in split(value)? {
        let (rule, trading) = match rule.split_once('"') {
            Some((rule, comment)) if comment.to_lowercase().contains("handlow") => (rule, true),
            Some(_) => return None,
            None => (rule, false),
        };
        let rule = rule.trim();
        let (days, times) = match rule.split_once(' ') {
            Some((days, times)) => (days, times.trim()),
            // Hours without days are for every day.
            None if rule == "off" || rule.starts_with(|c: char| c.is_ascii_digit()) => {
                ("Mo-Su", rule)
            }
            None => return None,
        };
        let times = match times {
            "off" | "closed" => Vec::new(),
            times => {
                let periods = times.split(',').map(|part| {
                    let (open, close) = part.trim().split_once('-')?;
                    period(open, close)
                });
                tidy(periods.collect::<Option<Times>>()?)?
            }
        };
        let set = |place: &mut Times| {
            if replaces || times.is_empty() {
                place.clone_from(&times);
            } else {
                place.extend(&times);
                *place = merged(std::mem::take(place));
            }
        };
        if trading {
            if days != "Su" {
                return None;
            }
            set(schedule.trading_sundays.get_or_insert_default());
            continue;
        }
        for part in days.split(',') {
            if part == "PH" {
                set(schedule.holidays.get_or_insert_default());
                continue;
            }
            let (first, last) = part.split_once('-').unwrap_or((part, part));
            let (first, last) = (day(first)?, day(last)?);
            let length = (last + 7 - first) % 7;
            for step in 0..=length {
                set(&mut schedule.week[(first + step) % 7]);
            }
        }
    }
    Some(schedule)
}

/// Splits into rules, and says of each whether it replaces earlier ones for the same day.
fn split(value: &str) -> Option<Vec<(bool, &str)>> {
    let mut rules = Vec::new();
    for group in value.split(';') {
        let group = group.trim();
        if group.is_empty() {
            continue;
        }
        // ", " starts a rule that adds to the others, but only before a day.
        let mut start = 0;
        let mut first = true;
        for (at, _) in group.match_indices(", ") {
            let next = group[at + 2..].trim_start();
            let starts_with_day =
                next.starts_with("PH") || next.get(..2).is_some_and(|name| day(name).is_some());
            if !starts_with_day {
                continue;
            }
            // "Sa, Su 10:00-14:00" is one rule, written with a space too many.
            if !group[start..at].contains(|c: char| c.is_ascii_digit() || c == 'f') {
                return None;
            }
            rules.push((first, &group[start..at]));
            (start, first) = (at + 2, false);
        }
        rules.push((first, &group[start..]));
    }
    (!rules.is_empty()).then_some(rules)
}

fn clock(minute: u16) -> String {
    let minute = if minute > DAY { minute - DAY } else { minute };
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn write(schedule: &Schedule) -> String {
    let times = |times: &Times| {
        if times.is_empty() {
            return "off".to_owned();
        }
        let periods = times
            .iter()
            .map(|(open, close)| format!("{}-{}", clock(*open), clock(*close)));
        periods.collect::<Vec<_>>().join(",")
    };
    if schedule.week.iter().all(|day| *day == [(0, DAY)]) && schedule.holidays.is_none() {
        return "24/7".into();
    }
    // Days with the same hours, in one piece: Mo-Fr, or Sa,Su.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (n, open) in schedule.week.iter().enumerate() {
        if open.is_empty() {
            continue;
        }
        match runs.last_mut() {
            Some((_, last)) if *last + 1 == n && schedule.week[*last] == *open => *last = n,
            _ => runs.push((n, n)),
        }
    }
    let run = |(first, last): &(usize, usize)| {
        let (from, to) = (WEEK[*first].as_str(), WEEK[*last].as_str());
        let days = match last - first {
            0 => from.to_owned(),
            1 => format!("{from},{to}"),
            _ => format!("{from}-{to}"),
        };
        format!("{days} {}", times(&schedule.week[*first]))
    };
    let runs: Vec<_> = runs.iter().map(run).collect();
    // After "; ", a day's rule cuts off the night before. ", " does not.
    let past_midnight = schedule
        .week
        .iter()
        .flatten()
        .any(|(_, close)| *close > DAY);
    let mut parts = Vec::new();
    if !runs.is_empty() {
        parts.push(runs.join(if past_midnight { ", " } else { "; " }));
    }
    if let Some(open) = &schedule.trading_sundays {
        parts.push(format!("Su {} {TRADING}", times(open)));
    }
    if let Some(open) = &schedule.holidays {
        parts.push(format!("PH {}", times(open)));
    }
    if parts.is_empty() {
        return "off".into();
    }
    parts.join("; ")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use Day::*;

    use super::*;

    const WEEKDAYS: &[Day] = &[Mo, Tu, We, Th, Fr];

    fn rule(days: &[Day], times: &[(&str, &str)]) -> HoursRule {
        let interval = |(open, close): &(&str, &str)| Interval {
            open: (*open).into(),
            close: (*close).into(),
        };
        HoursRule {
            days: days.to_vec(),
            closed: times.is_empty(),
            intervals: times.iter().map(interval).collect(),
        }
    }

    fn new_value(rules: &[HoursRule]) -> String {
        match compare(rules, None).unwrap() {
            Comparison::Different(value) => value,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn signs_are_written_like_mappers_do() {
        for (rules, expected) in [
            (
                vec![
                    rule(&[Sa], &[("08:00", "15:00")]),
                    rule(WEEKDAYS, &[("09:00", "20:00")]),
                ],
                "Mo-Fr 09:00-20:00; Sa 08:00-15:00",
            ),
            (
                vec![
                    rule(WEEKDAYS, &[("13:00", "17:00"), ("09:00", "12:00")]),
                    rule(&[Sa, Su, Ph], &[]),
                ],
                "Mo-Fr 09:00-12:00,13:00-17:00; PH off",
            ),
            (
                vec![
                    rule(&[Mo], &[("12:00", "18:00")]),
                    rule(&[Tu, We], &[("10:00", "14:00")]),
                ],
                "Mo 12:00-18:00; Tu,We 10:00-14:00",
            ),
            (
                vec![
                    rule(&[Mo, Tu, We, Th, Fr, Sa], &[("08:00", "22:00")]),
                    rule(&[TradingSu], &[("10:00", "18:00")]),
                ],
                "Mo-Sa 08:00-22:00; Su 10:00-18:00 \"tylko niedziele handlowe\"",
            ),
            (
                vec![
                    rule(&[Fr, Sa], &[("22:00", "02:00")]),
                    rule(&[Th], &[("20:00", "24:00")]),
                    rule(&[Ph], &[]),
                ],
                "Th 20:00-24:00, Fr,Sa 22:00-02:00; PH off",
            ),
            (vec![rule(&WEEK, &[("00:00", "24:00")])], "24/7"),
        ] {
            let value = new_value(&rules);
            assert_eq!(value, expected);
            assert_eq!(
                compare(&rules, Some(&value)),
                Some(Comparison::Same),
                "{value}"
            );
            assert!(is_valid(&value));
        }
    }

    #[test]
    fn a_tag_is_shown_like_a_sign() {
        let all = [
            rule(WEEKDAYS, &[("08:00", "12:00"), ("13:00", "20:00")]),
            rule(&[Sa], &[("22:00", "02:00")]),
            rule(&[TradingSu], &[("10:00", "18:00")]),
            rule(&[Ph], &[]),
        ];
        let tag = new_value(&all);
        assert_eq!(as_on_sign(&tag).unwrap(), all);
        assert_eq!(
            as_on_sign("Mo,We 09:00-17:00; Su off").unwrap(),
            [
                rule(&[Mo], &[("09:00", "17:00")]),
                rule(&[We], &[("09:00", "17:00")])
            ]
        );
        assert_eq!(as_on_sign("Mo-Fr 09:00-17:00 \"by appointment\""), None);
    }

    #[test]
    fn impossible_signs_are_not_written_down() {
        for rules in [
            vec![],
            vec![rule(&[Mo], &[("09:00", "25:00")])],
            vec![rule(&[Mo], &[("9:00", "17:00")])],
            vec![rule(&[Mo], &[("09:00", "09:00")])],
            vec![rule(&[Mo], &[("09:00", "13:00"), ("12:00", "17:00")])],
            vec![rule(&[Mo, Mo], &[("09:00", "17:00")])],
        ] {
            assert_eq!(compare(&rules, None), None, "{rules:?}");
        }
    }

    #[test]
    fn the_same_hours_in_other_words_are_no_change() {
        let sign = [
            rule(WEEKDAYS, &[("09:00", "20:00")]),
            rule(&[Sa], &[("08:00", "15:00")]),
        ];
        for tag in [
            "Mo-Fr 09:00-20:00; Sa 08:00-15:00",
            "Mo-Fr 09:00-20:00;Sa 08:00-15:00",
            "Mo-Fr 09:00-20:00, Sa 08:00-15:00",
            "Mo,Tu,We,Th,Fr 09:00-20:00; Sa 08:00-15:00; Su off",
            "Mo-Fr 09:00-20:00; Sa 08:00-15:00; PH,Su off",
            "Mo-Sa 09:00-20:00; Sa 08:00-15:00; PH closed",
            "Mo-Fr 09:00-20:00; Sa 08:00-15:00; Su 09:00-14:00 \"tylko niedziele handlowe\"",
        ] {
            assert_eq!(compare(&sign, Some(tag)), Some(Comparison::Same), "{tag}");
        }
    }

    #[test]
    fn a_change_keeps_what_the_sign_does_not_mention() {
        let sign = [
            rule(WEEKDAYS, &[("08:00", "20:00")]),
            rule(&[Sa], &[("08:00", "18:00")]),
        ];
        let different = |tag, value: &str| {
            assert_eq!(
                compare(&sign, Some(tag)),
                Some(Comparison::Different(value.into())),
                "{tag}"
            );
        };
        different(
            "Mo-Fr 09:00-20:00; Sa 08:00-18:00",
            "Mo-Fr 08:00-20:00; Sa 08:00-18:00",
        );
        different(
            "Mo-Fr 09:00-20:00; PH off",
            "Mo-Fr 08:00-20:00; Sa 08:00-18:00; PH off",
        );
        different(
            "Mo-Sa 09:00-20:00; Su 10:00-16:00 \"tylko niedziele handlowe\"",
            "Mo-Fr 08:00-20:00; Sa 08:00-18:00; Su 10:00-16:00 \"tylko niedziele handlowe\"",
        );
        // Open on Sundays before, and no longer on the sign.
        different("Mo-Su 08:00-20:00", "Mo-Fr 08:00-20:00; Sa 08:00-18:00");
    }

    #[test]
    fn guessed_days_give_way_to_those_on_the_map() {
        let fact = Fact {
            id: String::new(),
            photo_id: String::new(),
            kind: "hours".into(),
            text: Some("7:30 - 18:00".into()),
            hours: Some(vec![rule(WEEKDAYS, &[("07:30", "18:00")])]),
            days_guessed: true,
            quote: None,
            owner: osm_companion_api::Owner::Business,
            certain: true,
            temporary: false,
            area: None,
        };
        for (tag, expected) in [
            (None, Some("Mo-Fr 07:30-18:00")),
            (Some("Mo-Sa 07:30-18:00"), None),
            (Some("Mo-Fr 07:30-18:00; Sa 09:00-14:00"), None),
            (
                Some("Mo-Sa 08:00-17:00; PH off"),
                Some("Mo-Sa 07:30-18:00; PH off"),
            ),
            (
                Some("Mo-Fr 08:00-17:00; Sa 09:00-14:00"),
                Some("Mo-Fr 07:30-18:00; Sa 09:00-14:00"),
            ),
        ] {
            let expected = expected.map_or(Comparison::Same, |new| {
                Comparison::Different(new.to_owned())
            });
            assert_eq!(compare_fact(&fact, tag), Some(expected), "{tag:?}");
        }
    }

    #[test]
    fn a_trading_sunday_is_not_every_sunday() {
        let sign = [
            rule(&[Mo, Tu, We, Th, Fr, Sa], &[("08:00", "22:00")]),
            rule(&[TradingSu], &[("10:00", "18:00")]),
        ];
        let expected = "Mo-Sa 08:00-22:00; Su 10:00-18:00 \"tylko niedziele handlowe\"";
        assert_eq!(
            compare(&sign, Some("Mo-Sa 08:00-22:00; Su 10:00-18:00")),
            Some(Comparison::Different(expected.into()))
        );
        assert_eq!(
            compare(
                &sign,
                Some("Mo-Sa 08:00-22:00; Su 10:00-18:00 \"Niedziele handlowe\"")
            ),
            Some(Comparison::Same)
        );
    }

    #[test]
    fn unusual_notation_is_left_to_the_mapper() {
        let sign = [rule(WEEKDAYS, &[("09:00", "17:00")])];
        for tag in [
            "Mo-Fr 09:00-17:00 \"by appointment\"",
            "Apr-Oct Mo-Fr 09:00-17:00",
            "Mo-Fr sunrise-sunset",
            "Su[1] 10:00-14:00",
            "Sa, Su 17:00-02:00",
            "Mo-Fr 9-17",
            "Mo-Fr 09:00+",
            "Mo-Fr 09:00-20:00, 08:00-17:00", // A real value from Warsaw.
            "nonsense",
            "",
        ] {
            let expected = Comparison::Unclear("Mo-Fr 09:00-17:00".into());
            assert_eq!(compare(&sign, Some(tag)), Some(expected), "{tag}");
        }
        assert!(is_valid("Apr-Oct Mo-Fr 09:00-17:00") && !is_valid("whenever"));
    }

    /// 693 real values. `tests/data/opening_hours.txt` is © OpenStreetMap contributors, ODbL.
    #[test]
    fn real_values_keep_their_meaning_when_rewritten() {
        let values = include_str!("../../tests/data/opening_hours.txt");
        let (mut understood, mut total) = (0, 0);
        for value in values.lines().filter(|line| !line.trim().is_empty()) {
            total += 1;
            let Some(schedule) = read(value) else {
                continue;
            };
            understood += 1;
            let ours = write(&schedule);
            assert_eq!(read(&ours).as_ref(), Some(&schedule), "{value} -> {ours}");
        }
        assert!(understood * 10 > total * 7, "only {understood} of {total}");
    }
}
