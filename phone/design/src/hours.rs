//! Opening hours: one line for the days that are alike, with the times right after them.

use std::ops::Range;

use rune::{Color, El, col, text};

use crate::{
    text_size::{Style, TextSize},
    theme::{BODY, CHOSEN, SMALL, Theme},
};

/// Days that are alike, before and after a change. Times that stay are in both.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hours {
    /// Empty if the times say everything, such as a value of the map that the app cannot read.
    pub days: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Where opening hours are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoursLook {
    Usual,
    /// Next to things that matter more.
    Quiet,
    /// Where there is little room.
    Small,
}

/// Between days that are not alike. Old and new times of the same days are closer.
const GAP: f32 = 6.0;
const SMALL_GAP: f32 = 3.0;
/// How far a line goes in if it continues the one above.
const INDENT: f32 = 14.0;

impl Hours {
    /// Times that nothing happens to.
    #[must_use]
    pub fn same(days: String, times: String) -> Self {
        Self {
            days,
            old: Some(times.clone()),
            new: Some(times),
        }
    }

    fn line(&self, times: &str) -> String {
        format!("{} {times}", self.days).trim_start().to_owned()
    }

    fn is_same(&self) -> bool {
        self.old == self.new
    }

    /// The same for those who do not see it.
    fn spoken(&self) -> String {
        if self.is_same() {
            return self.line(self.new.as_deref().unwrap_or_default());
        }
        let old = self
            .old
            .as_ref()
            .map(|old| format!("old: {}", self.line(old)));
        let new = self
            .new
            .as_ref()
            .map(|new| format!("new: {}", self.line(new)));
        old.into_iter().chain(new).collect::<Vec<_>>().join(", ")
    }
}

/// All of it in one sentence, for the label of what contains it.
#[must_use]
pub fn hours_label(all: &[Hours]) -> Option<String> {
    let words = all.iter().map(Hours::spoken).collect::<Vec<_>>().join(", ");
    (!all.is_empty()).then_some(words)
}

/// The parts of a line that stay whole, such as "Mon–Fri" and "9:00–12:00,". A value of the map can
/// have longer ones, which have to break somewhere, and with large text sooner.
fn whole(words: &str, size: TextSize, style: Style) -> impl Iterator<Item = Range<usize>> {
    let most = 24.0 * style.size / size.font(style).size;
    let mut at = 0;
    words.split(' ').filter_map(move |part| {
        let range = at..at + part.len();
        at = range.end + 1;
        (part.chars().count() as f32 <= most).then_some(range)
    })
}

fn styles(look: HoursLook) -> (Style, Style) {
    match look {
        HoursLook::Small => (SMALL, SMALL),
        _ => (BODY, CHOSEN),
    }
}

/// Opening hours, and what changes about them: old times are struck out above the new ones, which are
/// stronger. What stays is there once.
#[must_use]
pub fn hours(t: &Theme, look: HoursLook, all: &[Hours]) -> El {
    let (usual, strong) = styles(look);
    let line = |words: String, style: Style, color: Color| {
        let parts: Vec<_> = whole(&words, t.size, style).collect();
        text(words)
            .font(t.font(style))
            .color(color)
            .w_full()
            .wrap_anywhere()
            .no_wrap_ranges(parts)
            .hanging_indent(INDENT)
    };
    let days = all.iter().map(|days| {
        if days.is_same() {
            let color = if look == HoursLook::Quiet {
                t.text_secondary
            } else {
                t.text
            };
            return line(days.spoken(), usual, color);
        }
        let old = days.old.as_ref().map(|old| {
            let words = days.line(old);
            let end = words.len();
            line(words, usual, t.text_secondary)
                .strike(0, end, None)
                .a11y_replace(0..end, format!("old: {}", days.line(old)))
        });
        let new = days.new.as_ref().map(|new| {
            let words = days.line(new);
            let end = words.len();
            line(words, strong, t.text).a11y_replace(0..end, format!("new: {}", days.line(new)))
        });
        col().w_full().gap(1.0).children(old).children(new)
    });
    let gap = if look == HoursLook::Small {
        SMALL_GAP
    } else {
        GAP
    };
    col().w_full().gap(gap).children(days)
}

/// How many lines `hours` needs in a place that is `width` wide, for those that need to know it in
/// advance.
#[must_use]
pub fn hours_lines(size: TextSize, look: HoursLook, all: &[Hours], width: f32) -> usize {
    let (usual, strong) = styles(look);
    let count = |words: String, style: Style| {
        let wide = |words: &str| size.width_of(words, style);
        let space = wide("a b") - wide("ab");
        let room = width - INDENT;
        let (mut lines, mut at) = (1, 0.0);
        for part in words.split(' ') {
            let part = wide(part);
            if at > 0.0 && at + space + part > width {
                lines += 1;
                at = INDENT;
            } else if at > 0.0 {
                at += space;
            }
            if part > room {
                // It breaks into several lines, which are not always full.
                lines += (part / room).ceil() as usize;
                at += part % room;
            } else {
                at += part;
            }
        }
        lines
    };
    let lines = all.iter().map(|days| {
        if days.is_same() {
            return count(days.spoken(), usual);
        }
        let old = days.old.as_ref().map(|old| count(days.line(old), usual));
        let new = days.new.as_ref().map(|new| count(days.line(new), strong));
        old.unwrap_or(0) + new.unwrap_or(0)
    });
    lines.sum()
}

#[cfg(test)]
mod tests {
    use rune::{Cx, Env, Runtime};

    use super::*;

    fn line(days: &str, old: Option<&str>, new: Option<&str>) -> Hours {
        Hours {
            days: days.into(),
            old: old.map(Into::into),
            new: new.map(Into::into),
        }
    }

    fn all() -> Vec<Hours> {
        vec![
            line("Mon–Fri", Some("9:00–18:00"), Some("8:00–20:00")),
            Hours::same("Sun".into(), "closed".into()),
            line("Public holidays", Some("closed"), None),
        ]
    }

    #[test]
    fn old_and_new_can_be_heard() {
        let words = "old: Mon–Fri 9:00–18:00, new: Mon–Fri 8:00–20:00, Sun closed, \
                     old: Public holidays closed";
        assert_eq!(hours_label(&all()).as_deref(), Some(words));
        assert_eq!(hours_label(&[]), None);

        let view = |(): &(), _: &mut Cx<()>| {
            let t = Theme::new(false, TextSize::NORMAL);
            hours(&t, HoursLook::Usual, &all())
        };
        let mut rt = Runtime::new((), view, (300.0, 300.0), Env::new(false, 1.0));
        rt.frame(0.0);
        let heard = format!("{:?}", rt.accessibility_tree());
        for part in words.split(", ") {
            assert!(heard.contains(part), "{part} is not in {heard}");
        }
    }

    struct Shown {
        size: TextSize,
        look: HoursLook,
        all: Vec<Hours>,
        width: f32,
        height: f32,
    }

    #[test]
    fn lines_are_counted_as_they_are_shown() {
        let long = vec![
            line("Mon, Wed, Fri", None, Some("8:00–12:00, 14:00–20:00")),
            Hours::same(
                String::new(),
                "Mo-Fr 09:00-12:00,13:00-14:00,15:00-18:00,19:00-20:00 \"or later\"".into(),
            ),
        ];
        let view = |s: &Shown, _: &mut Cx<Shown>| {
            let hours = hours(&Theme::new(false, s.size), s.look, &s.all);
            let hours = hours.on_layout(|s: &mut Shown, [.., height]| s.height = height);
            col().child(col().w(s.width).child(hours))
        };
        let looks = [HoursLook::Usual, HoursLook::Small];
        let sizes = [0.85, 1.0, 1.3, 2.0].map(TextSize::new);
        for (look, size) in looks
            .iter()
            .flat_map(|look| sizes.map(|size| (*look, size)))
        {
            for all in [all(), long.clone()] {
                for width in [110.0, 150.0, 200.0, 264.0, 340.0] {
                    // The largest times need more room than that.
                    let widest = size.width_of("14:00–20:00", styles(look).1);
                    if width < widest + INDENT {
                        continue;
                    }
                    let shown = Shown {
                        size,
                        look,
                        all: all.clone(),
                        width,
                        height: 0.0,
                    };
                    let mut rt = Runtime::new(shown, view, (400.0, 900.0), Env::new(false, 1.0));
                    rt.frame(0.0);
                    rt.frame(0.1);
                    // The gaps are less than a line.
                    let lines = (rt.state.height / size.line(styles(look).0)).floor();
                    let more = hours_lines(size, look, &all, width) as f32 - lines;
                    // It is not known where exactly a long part breaks, so there can be room to spare.
                    let is_strange = all.iter().any(|days| days.days.is_empty());
                    let spare = if is_strange { 0.0..=3.0 } else { 0.0..=0.0 };
                    assert!(
                        spare.contains(&more),
                        "{more} more, {all:?} at {width} and {size:?}"
                    );
                }
            }
        }
    }
}
