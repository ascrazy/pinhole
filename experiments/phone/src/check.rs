//! What survives in a photo's metadata. Never keeps the coordinates themselves.

use std::io::Cursor;

use exif::{In, Tag, Value};

#[derive(Debug, Clone, PartialEq)]
pub enum Location {
    Present,
    /// The tags exist but hold zeros, which is how Android hides a location.
    Blanked,
    Missing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Checked {
    pub format: &'static str,
    pub megabytes: f64,
    pub location: Location,
    pub time: bool,
    pub offset: bool,
    pub camera: Option<String>,
}

pub fn check(bytes: &[u8]) -> Checked {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .ok();
    let field = |tag| exif.as_ref()?.get_field(tag, In::PRIMARY);
    let text = |tag| match &field(tag)?.value {
        Value::Ascii(parts) => {
            let text = String::from_utf8_lossy(parts.first()?).trim().to_owned();
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    };
    let number = |tag| match &field(tag)?.value {
        Value::Rational(v) if v.len() == 3 => {
            Some(v[0].to_f64() + v[1].to_f64() / 60.0 + v[2].to_f64() / 3600.0)
        }
        _ => None,
    };
    let location = match number(Tag::GPSLatitude).zip(number(Tag::GPSLongitude)) {
        Some((lat, lon)) if lat.is_finite() && lon.is_finite() && (lat, lon) != (0.0, 0.0) => {
            Location::Present
        }
        Some(_) => Location::Blanked,
        None => Location::Missing,
    };
    Checked {
        format: format(bytes),
        megabytes: bytes.len() as f64 / 1e6,
        location,
        time: text(Tag::DateTimeOriginal).is_some(),
        offset: text(Tag::OffsetTimeOriginal).is_some(),
        camera: text(Tag::Model),
    }
}

fn format(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => "JPEG",
        [_, _, _, _, b'f', b't', b'y', b'p', brand @ ..] => match brand.get(..4) {
            Some(b"avif") => "AVIF",
            _ => "HEIC",
        },
        [0x89, b'P', b'N', b'G', ..] => "PNG",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_location_in_the_made_up_sign() {
        let checked = check(include_bytes!("../../m0/fixtures/sign-rotated-gps.jpg"));
        assert_eq!(
            (checked.format, checked.location),
            ("JPEG", Location::Present)
        );
        assert_eq!(check(b"nothing").location, Location::Missing);
    }
}
