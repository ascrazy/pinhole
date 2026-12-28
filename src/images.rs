//! Checks uploaded photos, reads their metadata and makes thumbnails.
//!
//! Decoded photos are far larger than their files, and the server has little memory. So only one is
//! decoded at a time ([`Turn`]), what that needs is known before it starts ([`MAX_DECODING`]), and
//! large JPEGs are never decoded to their full size.

use std::io::Cursor;

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use exif::{Exif, In, Rational, Tag, Value};
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, Limits, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngDecoder, webp::WebPDecoder},
    metadata::Orientation,
};
use sha2::{Digest, Sha256};
use tokio::{
    sync::{Semaphore, SemaphorePermit},
    task::{JoinError, spawn_blocking},
};
use zune_core::{
    bytestream::ZCursor,
    colorspace::ColorSpace,
    options::{DecoderOptions, JpegScale},
};
use zune_jpeg::JpegDecoder;

use crate::store::photos::{MimeType, NewPhoto};

const THUMBNAIL_EDGE: u32 = 512;
/// Phones have up to 200 megapixels, which are a few more in some of them. Mostly this limits how
/// long a photo keeps the processor busy.
const MAX_PIXELS: u64 = 210_000_000;
/// What working on one photo may need besides its file. The server has 512 MB for everything.
const MAX_DECODING: u64 = 256 * 1024 * 1024;
/// For what else a PNG holds, such as a compressed colour profile.
const MAX_PNG_EXTRAS: u64 = 16 * 1024 * 1024;
/// Enough for the phone's screen, also when zoomed in on a sign.
const LARGE_EDGE: u32 = 2000;
/// Larger images did not improve the readings in experiments/vision.
const MODEL_EDGE: u32 = 3000;

#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    #[error("only JPEG, PNG and WebP photos are supported")]
    Unsupported,
    /// The words follow "A photo was not accepted:" in the app.
    #[error(
        "it has too many pixels. Choose a lower resolution in the camera app and take it again"
    )]
    TooLarge,
    #[error("the photo is damaged: {0}")]
    Damaged(String),
}

impl From<image::ImageError> for ImageError {
    fn from(error: image::ImageError) -> Self {
        Self::Damaged(error.to_string())
    }
}

impl From<zune_jpeg::errors::DecodeErrors> for ImageError {
    fn from(error: zune_jpeg::errors::DecodeErrors) -> Self {
        Self::Damaged(error.to_string())
    }
}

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

enum Decoder<'a> {
    Jpeg {
        decoder: Box<JpegDecoder<ZCursor<&'a [u8]>>>,
        components: u64,
        /// Of all components together, at the full size.
        samples: u64,
    },
    Png(Box<PngDecoder<Cursor<&'a [u8]>>>),
    WebP(Box<WebPDecoder<Cursor<&'a [u8]>>>),
}

/// A photo of which only the header was read.
struct Opened<'a> {
    decoder: Decoder<'a>,
    mime_type: MimeType,
    /// As stored, so before turning it.
    width: u32,
    height: u32,
    orientation: Orientation,
    /// The longest edge that is wanted.
    edge: u32,
}

/// The smallest size at which a JPEG can be decoded without losing details that are wanted.
fn scale(longest: u32, edge: u32) -> Option<JpegScale> {
    [
        JpegScale::Eighth,
        JpegScale::Quarter,
        JpegScale::ThreeEighths,
        JpegScale::Half,
        JpegScale::FiveEighths,
        JpegScale::ThreeQuarters,
        JpegScale::SevenEighths,
    ]
    .into_iter()
    .find(|scale| longest as usize * scale.numerator() >= edge as usize * scale.denominator())
}

/// Reads the header, and refuses a photo that would need too much memory for a copy with this edge.
fn open(bytes: &[u8], edge: u32) -> Result<Opened<'_>, ImageError> {
    // The type comes from the bytes. File names and declared types can be wrong.
    let format = image::guess_format(bytes).map_err(|_| ImageError::Unsupported)?;
    let photo = match format {
        ImageFormat::Jpeg => open_jpeg(bytes, edge)?,
        ImageFormat::Png => {
            let mut limits = Limits::no_limits();
            limits.max_alloc = Some(MAX_PNG_EXTRAS);
            let mut decoder = PngDecoder::with_limits(Cursor::new(bytes), limits)?;
            let ((width, height), orientation) = (decoder.dimensions(), decoder.orientation()?);
            Opened {
                decoder: Decoder::Png(Box::new(decoder)),
                mime_type: MimeType::Png,
                width,
                height,
                orientation,
                edge,
            }
        }
        ImageFormat::WebP => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            let ((width, height), orientation) = (decoder.dimensions(), decoder.orientation()?);
            Opened {
                decoder: Decoder::WebP(Box::new(decoder)),
                mime_type: MimeType::Webp,
                width,
                height,
                orientation,
                edge,
            }
        }
        _ => return Err(ImageError::Unsupported),
    };
    let pixels = u64::from(photo.width) * u64::from(photo.height);
    if pixels > MAX_PIXELS || photo.needs() > MAX_DECODING {
        return Err(ImageError::TooLarge);
    }
    Ok(photo)
}

fn open_jpeg(bytes: &[u8], edge: u32) -> Result<Opened<'_>, ImageError> {
    let options = DecoderOptions::default()
        .set_strict_mode(false)
        .set_max_width(usize::MAX)
        .set_max_height(usize::MAX)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers()?;
    let size = decoder.dimensions().unwrap_or_default();
    let [width, height] = [size.0, size.1].map(|side| u32::try_from(side).unwrap_or(u32::MAX));
    if width == 0 || height == 0 {
        return Err(ImageError::Damaged("it has no size".into()));
    }
    let mut options = options.jpeg_set_scale(scale(width.max(height), edge));
    if decoder.input_colorspace() == Some(ColorSpace::Luma) {
        options = options.jpeg_set_out_colorspace(ColorSpace::Luma);
    }
    decoder.set_options(options);
    let raw = decoder.raw_output();
    let components = raw.num_components().unwrap_or(4) as u64;
    let planes = raw.layout().unwrap_or_default();
    let samples = planes.iter().map(|plane| plane.byte_size as u64).sum();
    drop(raw);
    let orientation = decoder.exif();
    let orientation = orientation.and_then(|exif| Orientation::from_exif_chunk(exif));
    Ok(Opened {
        decoder: Decoder::Jpeg {
            decoder: Box::new(decoder),
            components,
            samples,
        },
        mime_type: MimeType::Jpeg,
        width,
        height,
        orientation: orientation.unwrap_or(Orientation::NoTransforms),
        edge,
    })
}

impl Opened<'_> {
    /// At most how many bytes it takes to decode and shrink it. The factors follow from what the
    /// decoders allocate. For photos of all kinds, the peak was at most 3 MB above this. Measure it
    /// again when a decoder changes.
    fn needs(&self) -> u64 {
        let pixels = u64::from(self.width) * u64::from(self.height);
        // Of the picture that the decoder returns, how large it is, and what else it takes to get it.
        let (width, height, depth, extra) = match &self.decoder {
            Decoder::Jpeg {
                decoder,
                components,
                samples,
            } => {
                let options = decoder.options();
                let (width, height) = decoder.output_dimensions().unwrap_or((usize::MAX, 1));
                let (width, height) = (width as u64, height as u64);
                // Reduced sizes are first written as one plane of 16-bit numbers per component.
                let planes = match options.jpeg_get_scale() {
                    Some(_) => width.saturating_mul(height).saturating_mul(2 * components),
                    None => 0,
                };
                // Progressive ones first collect 16-bit coefficients of the full size.
                let coefficients = if decoder.buffers_all_coefficients() == Some(false) {
                    0
                } else {
                    samples * 2 + samples / 8
                };
                let depth = options.jpeg_get_out_colorspace().num_components() as u64;
                (width, height, depth, planes.saturating_add(coefficients))
            }
            Decoder::Png(decoder) => {
                let depth = decoder.color_type().bytes_per_pixel().into();
                (self.width.into(), self.height.into(), depth, 0)
            }
            Decoder::WebP(decoder) => {
                // Colours and transparency are decoded on their own. An animation also has a canvas.
                let extra = if decoder.has_animation() { 16 } else { 8 };
                let depth = decoder.color_type().bytes_per_pixel().into();
                (self.width.into(), self.height.into(), depth, extra * pixels)
            }
        };
        let picture = width.saturating_mul(height).saturating_mul(depth);
        // Shrinking makes it narrower first, and then less high.
        let (small_width, small_height) = fit(self.width, self.height, self.edge);
        let small = u64::from(small_width) * u64::from(small_height);
        let shrinking = u64::from(small_width) * height * depth + small * (depth + 3);
        // Turning it takes a second copy, when the picture is gone.
        picture.saturating_add(extra.max(shrinking)).max(small * 6)
    }

    /// The size when it is upright.
    fn upright(&self) -> (u32, u32) {
        match self.orientation {
            Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH => (self.height, self.width),
            _ => (self.width, self.height),
        }
    }

    /// Decodes it, and makes it upright and small enough. Shrinking comes first, because it saves
    /// memory for all that follows.
    fn picture(self) -> Result<RgbImage, ImageError> {
        let (width, height) = fit(self.width, self.height, self.edge);
        let (orientation, picture) = (self.orientation, decode(self.decoder)?);
        let mut small = if (picture.width(), picture.height()) == (width, height) {
            picture
        } else {
            shrink(&picture, width, height)?
        };
        small = DynamicImage::ImageRgb8(small.into_rgb8());
        small.apply_orientation(orientation);
        Ok(small.into_rgb8())
    }
}

fn decode(decoder: Decoder) -> Result<DynamicImage, ImageError> {
    let mut decoder = match decoder {
        Decoder::Jpeg { decoder, .. } => decoder,
        Decoder::Png(decoder) => return Ok(DynamicImage::from_decoder(*decoder)?),
        Decoder::WebP(decoder) => return Ok(DynamicImage::from_decoder(*decoder)?),
    };
    let pixels = decoder.decode()?;
    let (width, height) = decoder.output_dimensions().unwrap_or_default();
    let (width, height) = (width as u32, height as u32);
    let picture = if decoder.output_colorspace() == Some(ColorSpace::Luma) {
        image::GrayImage::from_raw(width, height, pixels).map(DynamicImage::ImageLuma8)
    } else {
        RgbImage::from_raw(width, height, pixels).map(DynamicImage::ImageRgb8)
    };
    picture.ok_or_else(|| ImageError::Damaged("it has another size than it says".into()))
}

/// The size at which the longest side is at most `edge`.
fn fit(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= edge {
        return (width, height);
    }
    let side = |side: u32| {
        let side =
            (u64::from(side) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest);
        u32::try_from(side).unwrap_or(edge).max(1)
    };
    (side(width), side(height))
}

/// Keeps small letters readable.
fn shrink(picture: &DynamicImage, width: u32, height: u32) -> Result<DynamicImage, ImageError> {
    let mut small = DynamicImage::new(width, height, picture.color());
    let options = ResizeOptions::new()
        .resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom))
        .use_alpha(false);
    Resizer::new()
        .resize(picture, &mut small, &options)
        .map_err(|error| ImageError::Damaged(error.to_string()))?;
    Ok(small)
}

/// Whether a photo can be accepted, going by its header. Fast, and takes little memory. The first
/// part of a file is enough to find out that it cannot, but then "damaged" means nothing.
pub fn check(bytes: &[u8]) -> Result<(), ImageError> {
    // Nothing needs more memory than the copy for the model.
    open(bytes, MODEL_EDGE).map(drop)
}

/// Checks a photo and prepares it for storage. Slow: decodes the whole image.
pub fn prepare(bytes: Vec<u8>, original_filename: Option<String>) -> Result<NewPhoto, ImageError> {
    // Otherwise it could be stored, but never read.
    check(&bytes)?;
    let photo = open(&bytes, THUMBNAIL_EDGE)?;
    let (mime_type, (width, height)) = (photo.mime_type, photo.upright());
    let thumbnail = jpeg(&photo.picture()?, 80)?;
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

/// A new JPEG, so it carries none of the original's metadata.
fn jpeg(picture: &RgbImage, quality: u8) -> Result<Vec<u8>, ImageError> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(picture)?;
    Ok(jpeg)
}

/// A copy for looking at closely on the phone.
pub fn large(original: &[u8]) -> Result<Vec<u8>, ImageError> {
    jpeg(&open(original, LARGE_EDGE)?.picture()?, 85)
}

/// The image that is sent to the vision model: upright, and without location or other metadata.
pub struct ModelImage {
    pub jpeg: Vec<u8>,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
}

pub fn for_model(original: &[u8]) -> Result<ModelImage, ImageError> {
    let picture = open(original, MODEL_EDGE)?.picture()?;
    let jpeg = jpeg(&picture, 90)?;
    Ok(ModelImage {
        sha256: hash(&jpeg),
        jpeg,
        width: picture.width(),
        height: picture.height(),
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
    use image::ImageReader;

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
    fn a_large_jpeg_is_never_decoded_to_its_full_size() {
        let (width, height) = (4800, 3600);
        let picture = RgbImage::from_fn(width, height, |x, _| {
            image::Rgb([if x < width / 2 { 0 } else { 255 }; 3])
        });
        let file = jpeg(&picture, 90).unwrap();
        for edge in [THUMBNAIL_EDGE, LARGE_EDGE, MODEL_EDGE] {
            let photo = open(&file, edge).unwrap();
            let Decoder::Jpeg { decoder, .. } = &photo.decoder else {
                panic!("not a JPEG");
            };
            let decoded = decoder.output_dimensions().unwrap().0 as u32;
            assert!((edge..width).contains(&decoded), "{decoded}");
            assert!(photo.needs() < 100 * 1024 * 1024);
            let small = photo.picture().unwrap();
            assert_eq!(small.dimensions(), (edge, edge * 3 / 4));
            assert!(small.get_pixel(5, 5).0[0] < 10 && small.get_pixel(edge - 5, 5).0[0] > 245);
        }
    }

    #[test]
    fn sizes_keep_their_proportions() {
        assert_eq!(fit(4000, 3000, 3000), (3000, 2250));
        assert_eq!(fit(3000, 4000, 2000), (1500, 2000));
        assert_eq!(fit(300, 200, 512), (300, 200));
        assert_eq!(fit(60_000, 3, 512), (512, 1));
    }

    #[test]
    fn grey_and_transparent_photos_work() {
        for picture in [
            DynamicImage::new_luma8(700, 600),
            DynamicImage::new_rgba8(700, 600),
            DynamicImage::new_luma_a16(700, 600),
        ] {
            let mut png = Cursor::new(Vec::new());
            picture.write_to(&mut png, ImageFormat::Png).unwrap();
            assert_eq!(prepare(png.into_inner(), None).unwrap().width, 700);
        }
        let mut grey = Vec::new();
        JpegEncoder::new(&mut grey)
            .encode_image(&DynamicImage::new_luma8(700, 600))
            .unwrap();
        assert_eq!(for_model(&grey).unwrap().width, 700);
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
