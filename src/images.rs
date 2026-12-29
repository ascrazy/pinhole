//! Checks uploaded photos and reads their metadata. What shrinks them is in `ai/src/photo.rs`, because
//! the phone needs it as well.

use std::io::Cursor;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use exif::{Exif, In, Rational, Tag, Value};
use image::ImageFormat;
use pinhole_api::Taken;
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    task::{JoinError, spawn_blocking},
};

pub use pinhole_ai::photo::{ImageError, ModelImage, check, for_model, large};
use pinhole_ai::photo::{Thumbnail, hash, thumbnail};

use crate::store::photos::{MimeType, NewPhoto};

static DECODING: Semaphore = Semaphore::const_new(1);

/// The right to hold a photo in memory and decode it. Everything that decodes stored or uploaded
/// photos waits for it, because only one fits into the server's memory.
pub struct Turn(#[expect(dead_code, reason = "held until it is dropped")] SemaphorePermit<'static>);

impl Turn {
    pub async fn wait() -> Self {
        #[expect(clippy::expect_used, reason = "nothing closes it")]
        Self(DECODING.acquire().await.expect("never closed"))
    }

    /// Does slow work on a thread of its own. The turn goes with it, because the work goes on when
    /// nobody waits for it any more.
    pub async fn run<T: Send + 'static>(
        self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Result<(T, Self), JoinError> {
        spawn_blocking(move || (work(), self)).await
    }
}

/// Checks a photo and prepares it for storage. Slow: decodes the whole image.
pub fn prepare(bytes: Vec<u8>, original_filename: Option<String>) -> Result<NewPhoto, ImageError> {
    let Thumbnail {
        jpeg: thumbnail,
        format,
        width,
        height,
    } = thumbnail(&bytes)?;
    let mime_type = match format {
        ImageFormat::Png => MimeType::Png,
        ImageFormat::WebP => MimeType::Webp,
        _ => MimeType::Jpeg,
    };
    let metadata = metadata(&bytes);
    Ok(NewPhoto {
        sha256: hash(&bytes),
        mime_type,
        width: width.into(),
        height: height.into(),
        original_filename,
        exif_location: metadata.location,
        exif_accuracy_m: metadata.accuracy_m,
        captured_local: metadata
            .captured_local
            .map(|time| time.to_string().replace(' ', "T")),
        captured_offset: metadata.captured_offset,
        captured_at: metadata.captured_at.map(|time| time.timestamp_millis()),
        thumbnail,
        original: bytes,
    })
}

#[derive(Debug, Default, PartialEq)]
struct Metadata {
    location: Option<(f64, f64)>,
    accuracy_m: Option<f64>,
    captured_local: Option<NaiveDateTime>,
    captured_offset: Option<String>,
    /// Known only with an offset or a GPS time.
    captured_at: Option<DateTime<Utc>>,
}

/// Missing or damaged metadata is normal and never an error.
fn metadata(bytes: &[u8]) -> Metadata {
    let Ok(exif) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else {
        return Metadata::default();
    };
    let captured_local = text(&exif, Tag::DateTimeOriginal)
        .and_then(|time| NaiveDateTime::parse_from_str(&time, "%Y:%m:%d %H:%M:%S").ok());
    let offset = text(&exif, Tag::OffsetTimeOriginal)
        .and_then(|text| text.parse::<chrono::FixedOffset>().ok());
    let captured_at = captured_local
        .zip(offset)
        .and_then(|(time, offset)| offset.from_local_datetime(&time).single())
        .map(|time| time.to_utc())
        .or_else(|| gps_time(&exif));
    Metadata {
        location: Taken::of(&exif)
            .location()
            .map(|location| (location.lat, location.lon)),
        accuracy_m: numbers(&exif, Tag::GPSHPositioningError)
            .and_then(|values| values.first().copied())
            .filter(|meters| meters.is_finite()),
        captured_local,
        captured_offset: offset.map(|offset| offset.to_string()),
        captured_at,
    }
}

fn text(exif: &Exif, tag: Tag) -> Option<String> {
    match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(parts) => {
            let text = String::from_utf8_lossy(parts.first()?).trim().to_owned();
            (!text.is_empty()).then_some(text)
        }
        _ => None,
    }
}

fn numbers(exif: &Exif, tag: Tag) -> Option<Vec<f64>> {
    match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Rational(values) => Some(values.iter().map(Rational::to_f64).collect()),
        _ => None,
    }
}

fn gps_time(exif: &Exif) -> Option<DateTime<Utc>> {
    let date = NaiveDate::parse_from_str(&text(exif, Tag::GPSDateStamp)?, "%Y:%m:%d").ok()?;
    let [hours, minutes, seconds] = numbers(exif, Tag::GPSTimeStamp)?.try_into().ok()?;
    let seconds: f64 = hours * 3600.0 + minutes * 60.0 + seconds;
    let time = NaiveTime::from_num_seconds_from_midnight_opt(seconds as u32, 0)?;
    Some(date.and_time(time).and_utc())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use image::DynamicImage;

    use super::*;

    const SIGN: &[u8] = include_bytes!("../tests/data/sign-rotated-gps.jpg");

    #[test]
    fn a_rotated_photo_with_gps_is_read_completely() {
        let photo = prepare(SIGN.to_vec(), Some("sign.jpg".into())).unwrap();
        assert_eq!(photo.sha256.len(), 64);
        let (lat, lon) = photo.exif_location.unwrap();
        assert!((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon));
        let local = photo.captured_local.unwrap();
        assert_eq!((local.len(), &local[10..11]), (19, "T"));
        assert!(photo.captured_offset.unwrap().starts_with(['+', '-']));
        assert!(photo.captured_at.is_some());
    }

    #[test]
    fn copies_have_no_metadata() {
        let photo = prepare(SIGN.to_vec(), None).unwrap();
        for copy in [
            photo.thumbnail,
            for_model(SIGN).unwrap().jpeg,
            large(SIGN).unwrap(),
        ] {
            assert_eq!(metadata(&copy), Metadata::default());
        }
    }

    #[test]
    fn a_photo_without_metadata_is_fine() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(30, 20)
            .write_to(&mut png, ImageFormat::Png)
            .unwrap();
        let photo = prepare(png.into_inner(), None).unwrap();
        assert_eq!((photo.width, photo.height), (30, 20));
        assert_eq!((photo.exif_location, photo.captured_local), (None, None));
    }
}
