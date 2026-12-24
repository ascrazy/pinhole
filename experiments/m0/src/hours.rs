//! Can the library validate and compare real values, and can we render our own?

use std::{collections::BTreeMap, fs, path::Path};

use anyhow::{Context, bail, ensure};
use chrono::{Days, NaiveDate, NaiveDateTime};
use opening_hours::OpeningHours;
use opening_hours_syntax::rules::RuleKind;

use crate::observation::{Day, Interval, Rule};

const DAY: u32 = 24 * 60;
const WEEK: u32 = 7 * DAY;
const DAYS: [Day; 7] = [
    Day::Mo,
    Day::Tu,
    Day::We,
    Day::Th,
    Day::Fr,
    Day::Sa,
    Day::Su,
];

/// Open periods in minutes from Monday 00:00. A period may run past the week's end.
type Week = Vec<(u32, u32)>;

/// An ordinary week. Public holidays need a country, which we do not configure.
fn monday() -> NaiveDateTime {
    NaiveDate::from_ymd_opt(2027, 3, 8)
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .expect("valid date")
}

pub fn week(value: &str) -> anyhow::Result<Week> {
    let parsed = value
        .parse::<OpeningHours>()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let from = monday();
    let to = from + Days::new(7);
    let mut open = Week::new();
    for period in parsed.iter_range(from, to) {
        if period.kind != RuleKind::Open {
            continue;
        }
        let minute = |t: NaiveDateTime| (t - from).num_minutes().clamp(0, WEEK.into()) as u32;
        let (start, end) = (minute(period.range.start), minute(period.range.end));
        match open.last_mut() {
            Some(last) if last.1 == start => last.1 = end,
            _ if start < end => open.push((start, end)),
            _ => {}
        }
    }
    // Sunday night running into Monday is one period, not two.
    if open.len() > 1 && open[0].0 == 0 && open[open.len() - 1].1 == WEEK {
        let (_, end) = open.remove(0);
        open.last_mut().expect("not empty").1 += end;
    }
    Ok(open)
}

fn clock(minute: u32) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

/// What the model would report for this week.
fn rules(week: &Week) -> Vec<Rule> {
    let mut days: BTreeMap<Day, Vec<Interval>> = BTreeMap::new();
    for &(mut start, end) in week {
        while start < end {
            let time = start % DAY;
            let length = end - start;
            let stop = if length < DAY || (time == 0 && length == DAY) {
                end
            } else {
                start - time + DAY
            };
            let close = match time + (stop - start) {
                close if close > DAY => close - DAY,
                close => close,
            };
            days.entry(DAYS[(start / DAY % 7) as usize])
                .or_default()
                .push(Interval {
                    open: clock(time),
                    close: clock(close),
                });
            start = stop;
        }
    }
    days.into_iter()
        .map(|(day, mut intervals)| {
            intervals.sort();
            Rule {
                days: vec![day],
                closed: false,
                intervals,
            }
        })
        .collect()
}

fn minutes(time: &str) -> anyhow::Result<u32> {
    let (h, m) = time.split_once(':').context("time is not HH:MM")?;
    ensure!(h.len() == 2 && m.len() == 2, "time is not HH:MM: {time}");
    let (h, m): (u32, u32) = (h.parse()?, m.parse()?);
    ensure!(m < 60 && h * 60 + m <= DAY, "impossible time: {time}");
    Ok(h * 60 + m)
}

/// Prototype of the deterministic renderer in docs/backend-plan.md §9.
pub fn render(rules: &[Rule]) -> anyhow::Result<String> {
    let mut by_day: BTreeMap<Day, String> = BTreeMap::new();
    let mut past_midnight = false;
    for rule in rules {
        ensure!(
            rule.closed == rule.intervals.is_empty(),
            "a rule needs intervals or closed, not both"
        );
        let mut intervals = Vec::new();
        for interval in &rule.intervals {
            let (open, close) = (minutes(&interval.open)?, minutes(&interval.close)?);
            ensure!(open != close && open < DAY, "empty interval");
            let end = if close < open { close + DAY } else { close };
            past_midnight |= close < open;
            intervals.push((open, end, format!("{}-{}", interval.open, interval.close)));
        }
        intervals.sort();
        if intervals.windows(2).any(|pair| pair[1].0 < pair[0].1) {
            bail!("overlapping intervals");
        }
        let text = if rule.closed {
            "off".to_owned()
        } else {
            let parts: Vec<_> = intervals.into_iter().map(|(_, _, text)| text).collect();
            parts.join(",")
        };
        for &day in &rule.days {
            if by_day.insert(day, text.clone()).is_some() {
                bail!("{day:?} appears twice");
            }
        }
    }
    ensure!(!by_day.is_empty(), "no days");
    let mut groups: Vec<(Day, Day, String)> = Vec::new();
    for (day, text) in by_day {
        match groups.last_mut() {
            Some((_, last, same))
                if *same == text && day != Day::Ph && day as u8 == *last as u8 + 1 =>
            {
                *last = day;
            }
            _ => groups.push((day, day, text)),
        }
    }
    let write = |(first, last, text): &(Day, Day, String)| match (first, last) {
        (Day::Ph, _) => format!("PH {text}"),
        (first, last) if first == last => format!("{first:?} {text}"),
        (first, last) if *last as u8 == *first as u8 + 1 => format!("{first:?},{last:?} {text}"),
        (first, last) => format!("{first:?}-{last:?} {text}"),
    };
    let (holiday, weekdays): (Vec<_>, Vec<_>) =
        groups.iter().partition(|(day, ..)| *day == Day::Ph);
    let mut parts = Vec::new();
    if past_midnight {
        // After ";", a day's rule replaces everything on that day, including the hours after
        // midnight from the night before. "," adds to them. "off" cuts them either way, so
        // closed days go first.
        let (closed, open): (Vec<_>, Vec<_>) =
            weekdays.into_iter().partition(|(.., text)| text == "off");
        parts.extend(closed.into_iter().map(write));
        parts.push(open.into_iter().map(write).collect::<Vec<_>>().join(", "));
    } else {
        parts.extend(weekdays.into_iter().map(write));
    }
    // Holidays replace the normal day, so they come last and always after ";".
    parts.extend(holiday.into_iter().map(write));
    parts.retain(|part| !part.is_empty());
    Ok(parts.join("; "))
}

/// Uses only weekdays and clock times, so one ordinary week describes it completely.
fn is_plain(value: &str) -> bool {
    const SPECIAL: [&str; 26] = [
        "PH", "SH", "week", "easter", "sunrise", "sunset", "dawn", "dusk", "unknown", "\"", "||",
        "+", "[", "/", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov",
        "Dec",
    ];
    let has_year = value
        .split(|c: char| !c.is_ascii_digit())
        .any(|number| number.len() == 4);
    value == "24/7" || !(has_year || SPECIAL.iter().any(|token| value.contains(token)))
}

/// Mistakes a person or model could plausibly write. A strict check should reject them all.
const MISTAKES: [&str; 14] = [
    "9-17",
    "Mo-Fr 9-17",
    "Mo-Fr 9:00-17:00",
    "Mo-Fr 09.00-17.00",
    "Mon-Fri 09:00-17:00",
    "mo-fr 09:00-17:00",
    "Mo–Fr 09:00–17:00",
    "Mo-Fr 9am-5pm",
    "Mo-Fr 09:00-17:00 Sa 10:00-16:00",
    "Mo-Fr 09:00-17:00;Sa 10:00-16:00",
    "Mo-Fr 09:00 - 17:00",
    "Mo-Fr 09:00-25:00",
    "daily 09:00-17:00",
    "Mo-Fr: 09:00-17:00",
];

pub fn run(file: &Path, verbose: bool, export: Option<&Path>) -> anyhow::Result<()> {
    let text = fs::read_to_string(file)?;
    let mut weeks = BTreeMap::<&str, (Week, Option<String>)>::new();
    let mut cut = 0;
    let values: Vec<_> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let (mut parsed, mut plain, mut stable, mut same_week, mut same_text) = (0, 0, 0, 0, 0);
    for value in &values {
        let expected = match week(value) {
            Ok(week) => week,
            Err(error) => {
                println!("- does not parse: `{value}`");
                if verbose {
                    println!("{error}");
                }
                continue;
            }
        };
        parsed += 1;
        weeks.insert(*value, (expected.clone(), None));
        if is_plain(value) && week(&value.replace("; ", ", ")).is_ok_and(|w| w != expected) {
            cut += 1;
        }
        let printed = value
            .parse::<OpeningHours>()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .to_string();
        if week(&printed).ok().as_ref() == Some(&expected) {
            stable += 1;
        } else {
            println!("- the library's own output changes meaning: `{value}` -> `{printed}`");
        }
        if !is_plain(value) {
            if verbose {
                println!("- not a plain week: `{value}`");
            }
            continue;
        }
        plain += 1;
        if expected.is_empty() {
            println!("- never open: `{value}`");
            continue;
        }
        let ours = render(&rules(&expected)).with_context(|| format!("rendering {value}"))?;
        let actual = week(&ours)?;
        weeks.insert(*value, (expected.clone(), Some(ours.clone())));
        if actual == expected {
            same_week += 1;
        } else {
            println!("- our rendering changes meaning: `{value}` -> `{ours}`");
        }
        same_text += usize::from(ours == *value);
    }
    if let Some(path) = export {
        fs::write(path, serde_json::to_vec(&weeks)?)?;
    }
    println!();
    println!("Values: {}. Parsed: {parsed}.", values.len());
    println!("Library output keeps the same week: {stable}/{parsed}.");
    println!(
        "Plain weekly schedules: {plain}. Rendered by us to the same week: {same_week}/{plain}."
    );
    println!("Of those, identical text: {same_text}/{plain}.");
    println!("Plain values where a semicolon changes the meaning: {cut}/{plain}.");

    println!("\n| Mistake | Library | Read as |");
    println!("| --- | --- | --- |");
    for mistake in MISTAKES {
        match mistake.parse::<OpeningHours>() {
            Ok(value) => println!("| `{mistake}` | **accepts** | `{value}` |"),
            Err(_) => println!("| `{mistake}` | rejects | |"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(days: &[Day], intervals: &[(&str, &str)]) -> Rule {
        Rule {
            days: days.to_vec(),
            closed: intervals.is_empty(),
            intervals: intervals
                .iter()
                .map(|&(open, close)| Interval {
                    open: open.into(),
                    close: close.into(),
                })
                .collect(),
        }
    }

    #[test]
    fn renders_grouped_days() {
        let rules = [
            rule(&[Day::Sa], &[("10:00", "16:00")]),
            rule(&DAYS[..5], &[("13:00", "17:00"), ("09:00", "12:00")]),
            rule(&[Day::Su, Day::Ph], &[]),
        ];
        assert_eq!(
            render(&rules).unwrap(),
            "Mo-Fr 09:00-12:00,13:00-17:00; Sa 10:00-16:00; Su off; PH off"
        );
    }

    #[test]
    fn rejects_bad_rules() {
        assert!(render(&[rule(&[Day::Mo], &[("09:00", "25:00")])]).is_err());
        assert!(render(&[rule(&[Day::Mo], &[("9:00", "17:00")])]).is_err());
        assert!(render(&[rule(&[Day::Mo], &[("09:00", "13:00"), ("12:00", "17:00")])]).is_err());
        assert!(render(&[rule(&[Day::Mo, Day::Mo], &[("09:00", "17:00")])]).is_err());
    }

    /// Both this library and opening_hours.js read ";" this way.
    #[test]
    fn a_semicolon_cuts_the_night_before() {
        let night = 4 * DAY + 22 * 60;
        let saturday = (5 * DAY + 10 * 60, 5 * DAY + 16 * 60);
        assert_eq!(
            week("Fr 22:00-02:00; Sa 10:00-16:00").unwrap(),
            [(night, 5 * DAY), saturday]
        );
        assert_eq!(
            week("Fr 22:00-02:00, Sa 10:00-16:00").unwrap(),
            [(night, 5 * DAY + 2 * 60), saturday]
        );
    }

    #[test]
    fn late_nights_survive_rendering() {
        let rules = [
            rule(&[Day::Fr, Day::Sa], &[("22:00", "02:00")]),
            rule(&[Day::Su, Day::Ph], &[]),
            rule(&[Day::Th], &[("20:00", "24:00")]),
        ];
        let text = render(&rules).unwrap();
        assert_eq!(text, "Su off; Th 20:00-24:00, Fr,Sa 22:00-02:00; PH off");
        assert_eq!(
            week(&text).unwrap().last(),
            Some(&(5 * DAY + 22 * 60, 6 * DAY + 2 * 60))
        );
    }

    #[test]
    fn equal_schedules_compare_equal() {
        let a = week("Mo-Fr 09:00-17:00; Sa 10:00-16:00").unwrap();
        assert_eq!(
            a,
            week("Mo,Tu,We,Th,Fr 09:00-17:00, Sa 10:00-16:00").unwrap()
        );
        assert_ne!(a, week("Mo-Fr 09:00-17:00").unwrap());
    }
}
