//! How large text is. Android's setting only reaches what gets its size here, so nothing else can make
//! a [`TextStyle`]: Clippy refuses it (see `clippy.toml`), and a [`Style`] is none.

use rune::{TextStyle, text::measure};

/// What a kind of text looks like, with the size that it has as long as Android's setting is not
/// changed. [`TextSize::font`] makes it ready to use.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub size: f32,
    pub weight: f32,
}

impl Style {
    #[must_use]
    pub const fn new(size: f32, weight: f32) -> Self {
        Self { size, weight }
    }

    /// Always the same size. Only for a sign that is drawn with letters, such as a tick or a number in
    /// a circle, and never for words.
    #[must_use]
    #[allow(clippy::disallowed_methods)] // One of the two places that may.
    pub const fn fixed(self) -> TextStyle {
        TextStyle::new(self.size, self.weight)
    }
}

/// The largest setting that counts. Android offers no more.
const MOST: f32 = 2.0;
/// The same for words on the map, which cover it.
const MOST_ON_MAP: f32 = 1.2;

/// The sizes in Android's own curves, and below it what they become at each setting.
const SIZES: [f32; 9] = [8.0, 10.0, 12.0, 14.0, 18.0, 20.0, 24.0, 30.0, 100.0];
const CURVES: [(f32, [f32; 9]); 6] = [
    (1.0, SIZES),
    (1.15, [9.2, 11.5, 13.8, 16.4, 19.8, 21.8, 25.2, 30.0, 100.0]),
    (1.3, [10.4, 13.0, 15.6, 18.8, 21.6, 23.6, 26.4, 30.0, 100.0]),
    (1.5, [12.0, 15.0, 18.0, 22.0, 24.0, 26.0, 28.0, 30.0, 100.0]),
    (1.8, [14.4, 18.0, 21.6, 24.4, 27.6, 30.8, 32.8, 34.8, 100.0]),
    (2.0, [16.0, 20.0, 24.0, 26.0, 30.0, 34.0, 36.0, 38.0, 100.0]),
];

fn between(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

/// As large as Android makes text of this `size`. Small text grows by the whole setting. Large text
/// grows less, because it is readable already and would leave no room.
fn scaled(size: f32, setting: f32) -> f32 {
    if setting <= 1.0 {
        return size * setting;
    }
    let on = |curve: &[f32; 9]| {
        let n = SIZES.partition_point(|known| *known <= size);
        if n == 0 {
            return size * curve[0] / SIZES[0];
        }
        if n == SIZES.len() {
            return size;
        }
        let part = (size - SIZES[n - 1]) / (SIZES[n] - SIZES[n - 1]);
        between(curve[n - 1], curve[n], part)
    };
    let n = CURVES.partition_point(|(known, _)| *known < setting);
    let (low, high) = (&CURVES[n - 1], &CURVES[n.min(CURVES.len() - 1)]);
    if low.0 >= high.0 {
        return on(&high.1);
    }
    let part = (setting - low.0) / (high.0 - low.0);
    between(on(&low.1), on(&high.1), part)
}

/// The text size that is set in Android. 1 is normal.
///
/// What holds text has to grow with it. That happens by itself without a fixed height, so the
/// components have a least height (`min_h`) and wrap their words. Where a page needs to know the room
/// in advance, the methods here tell. Nothing gets smaller than with normal text, because fingers
/// don't either.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSize(f32);

impl TextSize {
    pub const NORMAL: Self = Self(1.0);

    /// From what [`rune::Cx::system_text_scale`] says.
    #[must_use]
    pub fn new(setting: f32) -> Self {
        if setting.is_finite() && setting > 0.0 {
            Self(setting.min(MOST))
        } else {
            Self::NORMAL
        }
    }

    /// Whether text is larger than normal, so that words may need more lines.
    #[must_use]
    pub fn is_large(self) -> bool {
        self.0 > 1.0
    }

    #[must_use]
    #[allow(clippy::disallowed_methods)] // One of the two places that may.
    pub fn font(self, style: Style) -> TextStyle {
        TextStyle::new(scaled(style.size, self.0), style.weight)
    }

    /// For words on the map. They grow less.
    #[must_use]
    pub fn on_map(self, style: Style) -> TextStyle {
        Self(self.0.min(MOST_ON_MAP)).font(style)
    }

    /// Height of one line.
    #[must_use]
    pub fn line(self, style: Style) -> f32 {
        // What Rune makes of a style without a height of its own.
        self.font(style).size * 1.25
    }

    /// Height of something with one line of text, which is `height` with normal text.
    #[must_use]
    pub fn high(self, height: f32, style: Style) -> f32 {
        height + (self.line(style) - Self::NORMAL.line(style)).max(0.0)
    }

    /// Width of something with text, which is `width` with normal text.
    #[must_use]
    pub fn wide(self, width: f32, style: Style) -> f32 {
        width * (self.font(style).size / style.size).max(1.0)
    }

    /// Width of `words` without a break.
    #[must_use]
    pub fn width_of(self, words: &str, style: Style) -> f32 {
        measure(words, &[], self.font(style), None).0
    }

    /// Height of `words`, broken into lines that are `width` wide.
    #[must_use]
    pub fn height_of(self, words: &str, style: Style, width: f32) -> f32 {
        measure(words, &[], self.font(style), Some(width.max(1.0))).1
    }

    /// How much higher `words` are than with normal text.
    #[must_use]
    pub fn more(self, words: &str, style: Style, width: f32) -> f32 {
        if !self.is_large() {
            return 0.0;
        }
        let normal = Self::NORMAL.height_of(words, style, width);
        (self.height_of(words, style, width) - normal).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::TEXT_STYLES;

    #[test]
    fn normal_text_has_the_size_of_its_style() {
        for (name, style) in TEXT_STYLES {
            let font = TextSize::NORMAL.font(style);
            assert_eq!(
                (font.size, font.weight),
                (style.size, style.weight),
                "{name}"
            );
            assert_eq!(TextSize::NORMAL.high(52.0, style), 52.0);
            assert_eq!(TextSize::NORMAL.wide(112.0, style), 112.0);
        }
    }

    #[test]
    fn text_grows_like_androids() {
        let size = |setting, size| TextSize::new(setting).font(Style::new(size, 400.0)).size;
        for (setting, normal, expected) in [
            (0.85, 20.0, 17.0),
            (1.5, 12.0, 18.0),
            (1.5, 14.0, 22.0),
            (2.0, 14.0, 26.0),
            (2.0, 24.0, 36.0),
            // Between the sizes, and between the settings.
            (2.0, 16.0, 28.0),
            (1.9, 14.0, 25.2),
        ] {
            let size = size(setting, normal);
            assert!(
                (size - expected).abs() < 0.01,
                "{normal} at {setting}: {size}"
            );
        }
    }

    #[test]
    fn more_never_makes_text_smaller_or_changes_the_order() {
        let mut last = [0.0; TEXT_STYLES.len()];
        for step in 50..=220 {
            let size = TextSize::new(step as f32 / 100.0);
            let now = TEXT_STYLES.map(|(_, style)| size.font(style).size);
            assert!(now.is_sorted_by(|a, b| a >= b), "{now:?} at {step} %");
            assert!(now.iter().zip(last).all(|(now, last)| *now >= last));
            last = now;
        }
    }

    #[test]
    fn a_strange_setting_counts_as_normal() {
        for setting in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(TextSize::new(setting), TextSize::NORMAL);
        }
        assert_eq!(TextSize::new(5.0), TextSize::new(2.0));
    }

    #[test]
    fn small_text_makes_nothing_smaller_than_a_finger() {
        let small = TextSize::new(0.85);
        for (_, style) in TEXT_STYLES {
            assert_eq!(small.high(44.0, style), 44.0);
            assert_eq!(small.wide(108.0, style), 108.0);
        }
    }
}
