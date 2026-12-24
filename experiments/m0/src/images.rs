//! Format detection, metadata, and the resized copy that is sent to the model.

use std::io::Cursor;

use anyhow::{Context, bail};
use exif::{In, Tag, Value};
use image::{DynamicImage, ImageDecoder, ImageReader, codecs::jpeg::JpegEncoder, imageops};

const MAX_EDGE: u32 = 2576;
const MAX_VISUAL_TOKENS: u32 = 4784;
const PATCH: u32 = 28;

/// Detects the type from the bytes; file extensions lie.
pub fn sniff(bytes: &[u8]) -> &'static str {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => "jpeg",
        [0x89, b'P', b'N', b'G', ..] => "png",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "webp",
        [_, _, _, _, b'f', b't', b'y', b'p', brand @ ..] => match brand.get(..4) {
            Some(b"heic" | b"heix" | b"mif1" | b"msf1" | b"heim" | b"heis") => "heic",
            Some(b"avif") => "avif",
            _ => "other",
        },
        _ => "other",
    }
}

#[derive(Debug, Default, serde::Serialize)]
pub struct Metadata {
    pub gps: Option<(f64, f64)>,
    pub gps_accuracy_m: Option<f64>,
    pub captured_local: Option<String>,
    pub captured_offset: Option<String>,
    pub has_gps_time: bool,
    pub orientation: Option<u32>,
    pub camera: Option<String>,
}

pub fn metadata(bytes: &[u8]) -> anyhow::Result<Metadata> {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(bytes))
        .context("no readable EXIF")?;
    let text = |tag| {
        let field = exif.get_field(tag, In::PRIMARY)?;
        match &field.value {
            Value::Ascii(parts) => {
                let joined = parts
                    .iter()
                    .map(|part| String::from_utf8_lossy(part))
                    .collect::<Vec<_>>()
                    .join(" ");
                let trimmed = joined.trim().to_owned();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            _ => None,
        }
    };
    let rationals = |tag| match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Rational(values) => Some(values.iter().map(exif::Rational::to_f64).collect()),
        _ => None,
    };
    let degrees = |tag, reference, negative: &str| {
        let parts: Vec<f64> = rationals(tag)?;
        let [d, m, s] = parts[..] else { return None };
        let value = d + m / 60.0 + s / 3600.0;
        let sign = if text(reference)?.eq_ignore_ascii_case(negative) {
            -1.0
        } else {
            1.0
        };
        value.is_finite().then_some(sign * value)
    };
    let gps = degrees(Tag::GPSLatitude, Tag::GPSLatitudeRef, "S")
        .zip(degrees(Tag::GPSLongitude, Tag::GPSLongitudeRef, "W"))
        .filter(|&(lat, lon)| lat.abs() <= 90.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0));
    Ok(Metadata {
        gps,
        gps_accuracy_m: rationals(Tag::GPSHPositioningError).and_then(|v| v.first().copied()),
        captured_local: text(Tag::DateTimeOriginal),
        captured_offset: text(Tag::OffsetTimeOriginal),
        has_gps_time: exif.get_field(Tag::GPSTimeStamp, In::PRIMARY).is_some()
            && exif.get_field(Tag::GPSDateStamp, In::PRIMARY).is_some(),
        orientation: exif
            .get_field(Tag::Orientation, In::PRIMARY)
            .and_then(|field| field.value.get_uint(0)),
        camera: text(Tag::Model),
    })
}

/// Width and height as displayed, after applying the EXIF orientation.
pub fn dimensions(bytes: &[u8]) -> anyhow::Result<(u32, u32)> {
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let (w, h) = decoder.dimensions();
    use image::metadata::Orientation::{Rotate90, Rotate90FlipH, Rotate270, Rotate270FlipH};
    Ok(match decoder.orientation()? {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => (h, w),
        _ => (w, h),
    })
}

pub struct ModelImage {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

pub fn visual_tokens(w: u32, h: u32) -> u32 {
    w.div_ceil(PATCH) * h.div_ceil(PATCH)
}

/// Largest size within both model limits, keeping the aspect ratio and never enlarging.
pub fn fit(w: u32, h: u32) -> (u32, u32) {
    let mut scale = (f64::from(MAX_EDGE) / f64::from(w.max(h))).min(1.0);
    loop {
        let size = |edge: u32| ((f64::from(edge) * scale).round() as u32).max(1);
        let (fw, fh) = (size(w), size(h));
        if fw.max(fh) <= MAX_EDGE && visual_tokens(fw, fh) <= MAX_VISUAL_TOKENS {
            return (fw, fh);
        }
        scale *= 0.995;
    }
}

pub fn for_model(bytes: &[u8]) -> anyhow::Result<ModelImage> {
    if matches!(sniff(bytes), "heic" | "avif" | "other") {
        bail!("unsupported format: {}", sniff(bytes));
    }
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    let (width, height) = fit(picture.width(), picture.height());
    if (width, height) != (picture.width(), picture.height()) {
        picture = picture.resize_exact(width, height, imageops::FilterType::Lanczos3);
    }
    let mut jpeg = Vec::new();
    // Encoding from pixels only: nothing from the original's metadata is carried over.
    JpegEncoder::new_with_quality(&mut jpeg, 90).encode_image(&picture.to_rgb8())?;
    Ok(ModelImage {
        jpeg,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_respects_both_limits() {
        for (w, h) in [
            (4032, 3024),
            (3024, 4032),
            (8160, 6120),
            (4000, 1000),
            (2576, 2576),
        ] {
            let (fw, fh) = fit(w, h);
            assert!(fw.max(fh) <= MAX_EDGE);
            assert!(visual_tokens(fw, fh) <= MAX_VISUAL_TOKENS);
            let ratio = |a: u32, b: u32| f64::from(a) / f64::from(b);
            assert!((ratio(fw, fh) - ratio(w, h)).abs() < 0.01);
        }
        assert_eq!(fit(800, 600), (800, 600));
    }

    #[test]
    fn model_image_is_upright_and_has_no_metadata() {
        let original = include_bytes!("../fixtures/sign-rotated-gps.jpg");
        let before = metadata(original).unwrap();
        assert!(before.gps.is_some());
        assert_eq!(before.orientation, Some(6));

        let sent = for_model(original).unwrap();
        assert!(metadata(&sent.jpeg).is_err());
        assert!(!sent.jpeg.windows(4).any(|w| w == b"Exif"));
        assert_eq!((sent.width, sent.height), dimensions(original).unwrap());
        assert!(sent.width > sent.height, "the fixture is landscape upright");
    }
}
