//! Checks uploaded photos, reads their metadata and makes thumbnails.

use std::io::Cursor;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use exif::{Exif, In, Rational, Tag, Value};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, ImageReader, codecs::jpeg::JpegEncoder,
    imageops::FilterType,
};
use sha2::{Digest, Sha256};

use crate::store::photos::{MimeType, NewPhoto};

const THUMBNAIL_EDGE: u32 = 512;
const MAX_PIXELS: u64 = 64_000_000;
/// Enough for the phone's screen, also when zoomed in on a sign.
const LARGE_EDGE: u32 = 2000;
/// Larger images did not improve the readings in experiments/vision.
const MODEL_EDGE: u32 = 3000;

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("only JPEG, PNG and WebP photos are supported")]
    Unsupported,
    #[error("the photo has more than 64 megapixels")]
    TooManyPixels,
    #[error("the photo is damaged: {0}")]
    Damaged(#[from] image::ImageError),
}

/// Checks a photo and prepares it for storage. Slow: decodes the whole image.
pub fn prepare(bytes: Vec<u8>, original_filename: Option<String>) -> Result<NewPhoto, ImageError> {
    // The type comes from the bytes. File names and declared types can be wrong.
    let format = image::guess_format(&bytes).map_err(|_| ImageError::Unsupported)?;
    let mime_type = match format {
        ImageFormat::Jpeg => MimeType::Jpeg,
        ImageFormat::Png => MimeType::Png,
        ImageFormat::WebP => MimeType::Webp,
        _ => return Err(ImageError::Unsupported),
    };
    let mut decoder = ImageReader::with_format(Cursor::new(&bytes), format).into_decoder()?;
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(ImageError::TooManyPixels);
    }
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    let metadata = metadata(&bytes);
    Ok(NewPhoto {
        sha256: hash(&bytes),
        mime_type,
        width: picture.width().into(),
        height: picture.height().into(),
        original_filename,
        exif_location: metadata.location,
        exif_accuracy_m: metadata.accuracy_m,
        captured_local: metadata
            .captured_local
            .map(|time| time.to_string().replace(' ', "T")),
        captured_offset: metadata.captured_offset,
        captured_at: metadata.captured_at.map(|time| time.timestamp_millis()),
        thumbnail: small_jpeg(&picture, THUMBNAIL_EDGE, 80)?,
        original: bytes,
    })
}

/// A new JPEG, so it carries none of the original's metadata.
fn small_jpeg(picture: &DynamicImage, edge: u32, quality: u8) -> Result<Vec<u8>, ImageError> {
    let small = if picture.width().max(picture.height()) <= edge {
        picture.to_rgb8()
    } else if edge <= THUMBNAIL_EDGE {
        picture.thumbnail(edge, edge).to_rgb8()
    } else {
        // Slower, and keeps small letters readable.
        picture.resize(edge, edge, FilterType::CatmullRom).to_rgb8()
    };
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(&small)?;
    Ok(jpeg)
}

/// Decodes a stored original, upright.
fn upright(bytes: &[u8]) -> Result<DynamicImage, ImageError> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| ImageError::Unsupported)?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// A copy for looking at closely on the phone.
pub fn large(original: &[u8]) -> Result<Vec<u8>, ImageError> {
    small_jpeg(&upright(original)?, LARGE_EDGE, 85)
}

/// The image that is sent to the vision model: upright, and without location or other metadata.
pub struct ModelImage {
    pub jpeg: Vec<u8>,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

pub fn for_model(original: &[u8]) -> Result<ModelImage, ImageError> {
    let jpeg = small_jpeg(&upright(original)?, MODEL_EDGE, 90)?;
    let (width, height) =
        ImageReader::with_format(Cursor::new(&jpeg), ImageFormat::Jpeg).into_dimensions()?;
    Ok(ModelImage {
        sha256: hash(&jpeg),
        jpeg,
        width,
        height,
    })
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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
        location: location(&exif),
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

fn location(exif: &Exif) -> Option<(f64, f64)> {
    let degrees = |tag, reference, negative: &str| {
        let [degrees, minutes, seconds] = numbers(exif, tag)?.try_into().ok()?;
        let value: f64 = degrees + minutes / 60.0 + seconds / 3600.0;
        let negative = text(exif, reference)?.eq_ignore_ascii_case(negative);
        Some(if negative { -value } else { value })
    };
    let lat = degrees(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S")?;
    let lon = degrees(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W")?;
    // Android hides a location by writing zeros.
    let usable = lat.abs() <= 90.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0);
    usable.then_some((lat, lon))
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
    use super::*;

    const SIGN: &[u8] = include_bytes!("../tests/data/sign-rotated-gps.jpg");

    #[test]
    fn a_rotated_photo_with_gps_is_read_completely() {
        let raw = ImageReader::with_format(Cursor::new(SIGN), ImageFormat::Jpeg)
            .into_dimensions()
            .unwrap();
        let photo = prepare(SIGN.to_vec(), Some("sign.jpg".into())).unwrap();
        // The file is stored sideways, with a note to turn it.
        assert_eq!((photo.height, photo.width), (raw.0.into(), raw.1.into()));
        assert_eq!(photo.sha256.len(), 64);
        let (lat, lon) = photo.exif_location.unwrap();
        assert!((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon));
        let local = photo.captured_local.unwrap();
        assert_eq!((local.len(), &local[10..11]), (19, "T"));
        assert!(photo.captured_offset.unwrap().starts_with(['+', '-']));
        assert!(photo.captured_at.is_some());
    }

    #[test]
    fn thumbnails_are_small_upright_and_without_metadata() {
        let photo = prepare(SIGN.to_vec(), None).unwrap();
        let small = image::load_from_memory(&photo.thumbnail).unwrap();
        assert_eq!(small.width().max(small.height()), THUMBNAIL_EDGE);
        assert_eq!(small.width() > small.height(), photo.width > photo.height);
        assert_eq!(metadata(&photo.thumbnail), Metadata::default());
    }

    #[test]
    fn the_model_gets_an_upright_image_without_metadata() {
        let photo = prepare(SIGN.to_vec(), None).unwrap();
        let sent = for_model(SIGN).unwrap();
        assert_eq!(metadata(&sent.jpeg), Metadata::default());
        assert_eq!(sent.width > sent.height, photo.width > photo.height);
        assert!(sent.width.max(sent.height) <= MODEL_EDGE);
        assert_eq!(sent.sha256.len(), 64);
        assert_eq!(metadata(&large(SIGN).unwrap()), Metadata::default());
    }

    #[test]
    fn bad_files_are_refused() {
        let kind = |bytes: &[u8]| prepare(bytes.to_vec(), None).unwrap_err();
        assert!(matches!(kind(b"not a photo"), ImageError::Unsupported));
        assert!(matches!(kind(b"GIF89a......"), ImageError::Unsupported));
        assert!(matches!(kind(&SIGN[..400]), ImageError::Damaged(_)));
        let heic = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
        assert!(matches!(kind(heic), ImageError::Unsupported));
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
