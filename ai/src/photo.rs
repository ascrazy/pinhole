//! Shrinks photos, for the model and for looking at them.
//!
//! Decoded photos are far larger than their files, and neither the server nor a phone has much memory.
//! So what decoding needs is known before it starts ([`MAX_DECODING`]), and large JPEGs are never
//! decoded to their full size. Whoever uses this does so for one photo at a time.

use std::io::Cursor;

use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use image::{
    DynamicImage, ImageDecoder, ImageFormat, Limits, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngDecoder, webp::WebPDecoder},
    metadata::Orientation,
};
use pinhole_api::{Clock, Location, MimeType, NewPhoto};
use sha2::{Digest, Sha256};
use zune_core::{
    bytestream::ZCursor,
    colorspace::ColorSpace,
    options::{DecoderOptions, JpegScale},
};
use zune_jpeg::JpegDecoder;

const THUMBNAIL_EDGE: u32 = 512;
/// Phones have up to 200 megapixels, which are a few more in some of them. Mostly this limits how
/// long a photo keeps the processor busy.
const MAX_PIXELS: u64 = 210_000_000;
/// What working on one photo may need besides its file. The server has 512 MB for everything.
pub const MAX_DECODING: u64 = 256 * 1024 * 1024;
/// For what else a PNG holds, such as a compressed colour profile.
const MAX_PNG_EXTRAS: u64 = 16 * 1024 * 1024;
/// Enough for the phone's screen, also when zoomed in on a sign.
const LARGE_EDGE: u32 = 2000;
/// Larger images did not improve the readings in experiments/vision.
const MODEL_EDGE: u32 = 3000;
/// Usual ones have less than half of it. As text in a request, it becomes a third longer.
const MAX_MODEL_BYTES: usize = 5_500_000;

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
    format: ImageFormat,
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
                format,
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
                format,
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
        format: ImageFormat::Jpeg,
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

/// What the server gets to know about a photo. Fast: reads only the header, so a photo can still be damaged.
/// [`thumbnail`] notices that.
pub fn describe(bytes: &[u8], location: Location) -> Result<NewPhoto, ImageError> {
    let photo = open(bytes, MODEL_EDGE)?;
    let ((width, height), clock) = (photo.upright(), Clock::of_photo(bytes));
    Ok(NewPhoto {
        sha256: hash(bytes),
        mime_type: match photo.format {
            ImageFormat::Png => MimeType::Png,
            ImageFormat::WebP => MimeType::Webp,
            _ => MimeType::Jpeg,
        },
        byte_size: u32::try_from(bytes.len()).unwrap_or(u32::MAX),
        width,
        height,
        location,
        captured_local: clock.local,
        captured_offset: clock.offset,
    })
}

/// A small copy, for lists. Slow: decodes the whole image. Refuses what the model could not get later.
pub fn thumbnail(bytes: &[u8]) -> Result<Vec<u8>, ImageError> {
    // Nothing needs more memory than the copy for the model.
    open(bytes, MODEL_EDGE)?;
    jpeg_of(&open(bytes, THUMBNAIL_EDGE)?.picture()?, 80)
}

/// A new JPEG, so it carries none of the original's metadata.
fn jpeg_of(picture: &RgbImage, quality: u8) -> Result<Vec<u8>, ImageError> {
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality).encode_image(picture)?;
    Ok(jpeg)
}

/// A copy for looking at closely on the phone.
pub fn large(original: &[u8]) -> Result<Vec<u8>, ImageError> {
    jpeg_of(&open(original, LARGE_EDGE)?.picture()?, 85)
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
    let mut quality = 90;
    let mut jpeg = jpeg_of(&picture, quality)?;
    while jpeg.len() > MAX_MODEL_BYTES && quality > 40 {
        quality -= 10;
        jpeg = jpeg_of(&picture, quality)?;
    }
    Ok(ModelImage {
        sha256: hash(&jpeg),
        jpeg,
        width: picture.width(),
        height: picture.height(),
    })
}

/// The same for a JPEG that [`for_model`] has made elsewhere.
pub fn as_sent(jpeg: Vec<u8>) -> Result<ModelImage, ImageError> {
    let photo = open(&jpeg, MODEL_EDGE)?;
    let (width, height) = photo.upright();
    Ok(ModelImage {
        sha256: hash(&jpeg),
        width,
        height,
        jpeg,
    })
}

/// Whether [`for_model`] could have made this: a JPEG that is not too large. Reads only the header.
pub fn is_for_model(bytes: &[u8]) -> bool {
    let is_jpeg = matches!(image::guess_format(bytes), Ok(ImageFormat::Jpeg));
    is_jpeg
        && open_jpeg(bytes, MODEL_EDGE)
            .is_ok_and(|photo| photo.width.max(photo.height) <= MODEL_EDGE)
}

/// As both sides name photos.
pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SIGN: &[u8] = include_bytes!("../../tests/data/sign-rotated-gps.jpg");

    #[test]
    fn copies_are_small_upright_and_without_metadata() {
        let raw = image::ImageReader::with_format(Cursor::new(SIGN), ImageFormat::Jpeg)
            .into_dimensions()
            .unwrap();
        let small = thumbnail(SIGN).unwrap();
        // The file is stored sideways, with a note to turn it.
        let photo = open(SIGN, MODEL_EDGE).unwrap().upright();
        assert_eq!((photo.1, photo.0), raw);
        let picture = image::load_from_memory(&small).unwrap();
        assert_eq!(picture.width().max(picture.height()), THUMBNAIL_EDGE);
        let sent = for_model(SIGN).unwrap();
        assert!(sent.width.max(sent.height) <= MODEL_EDGE);
        assert_eq!(sent.sha256.len(), 64);
        for (width, height) in [
            (picture.width(), picture.height()),
            (sent.width, sent.height),
        ] {
            assert_eq!(width > height, photo.0 > photo.1);
        }
        let again = as_sent(sent.jpeg.clone()).unwrap();
        assert_eq!(
            (again.sha256, again.width, again.height),
            (sent.sha256, sent.width, sent.height)
        );
        assert!(is_for_model(&sent.jpeg) && !is_for_model(&sent.jpeg[..400]));
        for copy in [small, sent.jpeg, large(SIGN).unwrap()] {
            assert!(!copy.windows(4).any(|part| part == b"Exif"));
        }
    }

    #[test]
    fn a_photo_is_described_without_its_picture() {
        let at = Location {
            lat: 52.0,
            lon: 4.0,
        };
        let photo = describe(SIGN, at).unwrap();
        assert_eq!(photo.sha256, hash(SIGN));
        assert_eq!(photo.byte_size as usize, SIGN.len());
        assert_eq!((photo.mime_type, photo.location), (MimeType::Jpeg, at));
        assert!(photo.captured_local.is_some() && photo.captured_offset.is_some());
        assert!(matches!(
            describe(b"GIF89a......", at),
            Err(ImageError::Unsupported)
        ));
    }

    #[test]
    fn bad_files_are_refused() {
        let kind = |bytes: &[u8]| thumbnail(bytes).err().unwrap();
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
        let file = jpeg_of(&picture, 90).unwrap();
        for edge in [THUMBNAIL_EDGE, LARGE_EDGE, MODEL_EDGE] {
            let photo = open(&file, edge).unwrap();
            let Decoder::Jpeg { decoder, .. } = &photo.decoder else {
                panic!("not a JPEG");
            };
            let decoded = decoder.output_dimensions().unwrap().0 as u32;
            assert!((edge..width).contains(&decoded), "{decoded}");
            assert!(photo.needs() < 100 * 1024 * 1024);
            assert!(!is_for_model(&file));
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
            let small = thumbnail(png.get_ref()).unwrap();
            assert_eq!(image::load_from_memory(&small).unwrap().width(), 512);
        }
        let mut grey = Vec::new();
        JpegEncoder::new(&mut grey)
            .encode_image(&DynamicImage::new_luma8(700, 600))
            .unwrap();
        assert_eq!(for_model(&grey).unwrap().width, 700);
    }
}
