//! Where and when a photo was taken, from its metadata. Only the phone sees that. The server gets what it
//! says, see [`NewPhoto`](crate::data::NewPhoto).

use std::io::Cursor;

use chrono::{FixedOffset, NaiveDateTime};
use exif::{Exif, In, Rational, Tag, Value};

use crate::data::Location;

/// What the metadata of a photo says about where it was taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Taken {
    At(Location),
    /// There is a place for it, but only zeros in it. That is how Android hides a location from apps.
    /// A camera that does not know where it is can do the same.
    Blank,
    Unknown,
}

impl Taken {
    /// Reads the metadata of a whole file.
    pub fn of_photo(photo: &[u8]) -> Self {
        let exif = exif::Reader::new().read_from_container(&mut Cursor::new(photo));
        exif.map_or(Self::Unknown, |exif| Self::of(&exif))
    }

    pub fn of(exif: &Exif) -> Self {
        let lat = numbers(exif, Tag::GPSLatitude);
        let lon = numbers(exif, Tag::GPSLongitude);
        let (Some(lat), Some(lon)) = (lat, lon) else {
            return Self::Unknown;
        };
        // Zero divided by zero is not a number.
        if lat.iter().chain(&lon).all(|n| *n == 0.0 || n.is_nan()) {
            return Self::Blank;
        }
        let lat = degrees(&lat, sign(exif, Tag::GPSLatitudeRef, b'N', b'S'));
        let lon = degrees(&lon, sign(exif, Tag::GPSLongitudeRef, b'E', b'W'));
        match lat.zip(lon) {
            Some((lat, lon)) if lat.abs() <= 90.0 && lon.abs() <= 180.0 => {
                Self::At(Location { lat, lon })
            }
            _ => Self::Unknown,
        }
    }

    pub fn location(self) -> Option<Location> {
        match self {
            Self::At(location) => Some(location),
            Self::Blank | Self::Unknown => None,
        }
    }
}

/// When a photo was taken, by the camera's own clock.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Clock {
    /// Such as `2026-12-24T19:58:03`.
    pub local: Option<String>,
    /// Such as `+01:00`.
    pub offset: Option<String>,
}

impl Clock {
    /// Reads the metadata of a whole file. Missing or damaged metadata is normal and never an error.
    pub fn of_photo(photo: &[u8]) -> Self {
        let exif = exif::Reader::new().read_from_container(&mut Cursor::new(photo));
        exif.map_or_else(|_| Self::default(), |exif| Self::of(&exif))
    }

    fn of(exif: &Exif) -> Self {
        let time = text(exif, Tag::DateTimeOriginal);
        let time =
            time.and_then(|time| NaiveDateTime::parse_from_str(&time, "%Y:%m:%d %H:%M:%S").ok());
        let offset = text(exif, Tag::OffsetTimeOriginal);
        let offset = offset.and_then(|offset| offset.parse::<FixedOffset>().ok());
        Self {
            local: time.map(|time| time.format("%Y-%m-%dT%H:%M:%S").to_string()),
            offset: offset.map(|offset| offset.to_string()),
        }
    }
}

fn text(exif: &Exif, tag: Tag) -> Option<String> {
    let Value::Ascii(parts) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    Some(String::from_utf8_lossy(parts.first()?).trim().to_owned())
}

fn numbers(exif: &Exif, tag: Tag) -> Option<Vec<f64>> {
    match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Rational(values) => Some(values.iter().map(Rational::to_f64).collect()),
        _ => None,
    }
}

/// 1 for `plus`, and -1 for `minus`.
fn sign(exif: &Exif, tag: Tag, plus: u8, minus: u8) -> Option<f64> {
    let Value::Ascii(parts) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    match parts.first()?.trim_ascii().first()?.to_ascii_uppercase() {
        letter if letter == plus => Some(1.0),
        letter if letter == minus => Some(-1.0),
        _ => None,
    }
}

fn degrees(parts: &[f64], sign: Option<f64>) -> Option<f64> {
    let [degrees, minutes, seconds] = parts else {
        return None;
    };
    Some(sign? * (degrees + minutes / 60.0 + seconds / 3600.0))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use exif::{Field, experimental::Writer};

    use super::*;

    /// The metadata of a photo with these fractions, for the latitude and for the longitude.
    fn taken(lat: [(u32, u32); 3], lon: [(u32, u32); 3], signs: [&str; 2]) -> Taken {
        let parts = |parts: [(u32, u32); 3]| {
            Value::Rational(parts.map(|(num, denom)| Rational { num, denom }).to_vec())
        };
        let letter = |letter: &str| Value::Ascii(vec![letter.as_bytes().to_vec()]);
        let field = |tag, value| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        };
        let fields = [
            field(Tag::GPSLatitudeRef, letter(signs[0])),
            field(Tag::GPSLatitude, parts(lat)),
            field(Tag::GPSLongitudeRef, letter(signs[1])),
            field(Tag::GPSLongitude, parts(lon)),
        ];
        let mut writer = Writer::new();
        for field in &fields {
            writer.push_field(field);
        }
        let mut bytes = Cursor::new(Vec::new());
        writer.write(&mut bytes, false).unwrap();
        let exif = exif::Reader::new().read_raw(bytes.into_inner()).unwrap();
        Taken::of(&exif)
    }

    #[test]
    fn a_location_has_a_side_of_the_world() {
        let (lat, lon) = ([(52, 1), (30, 1), (0, 1)], [(3, 1), (0, 1), (36, 1)]);
        let at = |lat, lon| Taken::At(Location { lat, lon });
        assert_eq!(taken(lat, lon, ["N", "E"]), at(52.5, 3.01));
        assert_eq!(taken(lat, lon, ["S", "w"]), at(-52.5, -3.01));
        assert_eq!(taken(lat, lon, ["N", ""]), Taken::Unknown);
        assert_eq!(taken(lat, [(181, 1); 3], ["N", "E"]), Taken::Unknown);
        assert_eq!(taken(lat, [(1, 0); 3], ["N", "E"]), Taken::Unknown);
    }

    #[test]
    fn the_clock_of_a_camera_is_read() {
        let photo = include_bytes!("../../../tests/data/sign-rotated-gps.jpg");
        let Clock { local, offset } = Clock::of_photo(photo);
        let local = local.unwrap();
        assert_eq!((local.len(), &local[10..11]), (19, "T"));
        assert!(offset.unwrap().starts_with(['+', '-']));
        assert_eq!(Clock::of_photo(b"nothing"), Clock::default());
    }

    #[test]
    fn a_blank_location_is_not_an_unknown_one() {
        // Android overwrites everything, but cameras can write a whole zero.
        assert_eq!(taken([(0, 0); 3], [(0, 0); 3], ["", ""]), Taken::Blank);
        assert_eq!(taken([(0, 1); 3], [(0, 1); 3], ["N", "E"]), Taken::Blank);
        assert_eq!(Taken::of_photo(b"nothing"), Taken::Unknown);
    }
}
