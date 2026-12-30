//! Turning the bytes of one image file into a thumbnail: decode, turn the
//! right way up, cut out the central square, scale down, encode.
//!
//! This is pure computation on untrusted input, and is meant to run in the
//! helper process only (see [`super`]): a decoder bug may panic, loop or run
//! out of memory there without taking the server with it. The limits below
//! keep a well-formed but enormous image from doing the same on a small
//! machine.
//!
//! The format is recognised from the content, not from the file name.
//!
//! JPEG has its own path: its decoder can rebuild the picture at 1/2, 1/4 or
//! 1/8 of its size straight from the compressed data, so a 12-megapixel
//! photo needs a fraction of the time and memory of a full decode.
//!
//! Colour profiles (ICC) are ignored: wide-gamut (Display P3) photos look
//! slightly duller in the thumbnail than in the viewer.

use std::io::Cursor;

use image::{
    DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageError, ImageFormat,
    ImageReader, Limits, RgbImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    imageops::FilterType,
    metadata::Orientation,
};
use zune_core::{
    bytestream::ZCursor,
    colorspace::ColorSpace,
    options::{DecoderOptions, JpegScale},
};
use zune_jpeg::JpegDecoder;

use super::{EDGE, JPEG_QUALITY, MAX_OUTPUT_BYTES};

/// Largest image whose every pixel is held in memory: PNG, GIF, WebP, and
/// the JPEGs that cannot be decoded at a reduced size. 32 megapixels of
/// RGBA are 128 MB.
const MAX_PIXELS_FULL: u64 = 32_000_000;

/// Largest JPEG decoded at a reduced size; at 1/8 it needs 1/64 of the
/// memory of its pixels.
const MAX_PIXELS_JPEG_SCALED: u64 = 200_000_000;

/// Memory limit of the full decode, which also catches 16 bits per channel.
const MAX_ALLOC: u64 = 192 * 1024 * 1024;

/// An encoded thumbnail.
#[derive(Debug)]
pub struct Thumb {
    pub kind: Kind,
    pub data: Vec<u8>,
}

/// How a thumbnail is encoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    /// Only for images with see-through parts.
    Png,
}

/// Why there is no thumbnail.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("not a supported image format")]
    Unsupported,
    #[error("the image is too large")]
    TooLarge,
    #[error("invalid image: {0}")]
    Invalid(String),
}

impl From<ImageError> for RenderError {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::Limits(_) => Self::TooLarge,
            ImageError::Unsupported(_) => Self::Unsupported,
            other => Self::Invalid(other.to_string()),
        }
    }
}

/// Makes the thumbnail of the image file `bytes`.
pub fn make(bytes: &[u8]) -> Result<Thumb, RenderError> {
    let format = image::guess_format(bytes).map_err(|_| RenderError::Unsupported)?;
    let (image, orientation) = match format {
        ImageFormat::Jpeg => decode_jpeg(bytes)?,
        ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP => decode_full(bytes, format)?,
        _ => return Err(RenderError::Unsupported),
    };
    encode(&square(&image, orientation))
}

fn decode_jpeg(bytes: &[u8]) -> Result<(DynamicImage, Orientation), RenderError> {
    // RGB whatever the file holds (gray, CMYK). The decoder's own limit of
    // 16384 pixels a side is lifted: the pixel limits here replace it.
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(usize::from(u16::MAX))
        .set_max_height(usize::from(u16::MAX));
    let invalid = |error: zune_jpeg::errors::DecodeErrors| RenderError::Invalid(error.to_string());

    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder.decode_headers().map_err(invalid)?;
    let (width, height) = decoder
        .dimensions()
        .ok_or_else(|| RenderError::Invalid("no image size".to_string()))?;
    let pixels = width as u64 * height as u64;
    // Progressive (and other multi-scan) files keep the coefficients of the
    // whole image in memory, however small the result.
    let limit = if decoder.buffers_all_coefficients() == Some(true) {
        MAX_PIXELS_FULL
    } else {
        MAX_PIXELS_JPEG_SCALED
    };
    if pixels > limit {
        return Err(RenderError::TooLarge);
    }
    let orientation = decoder
        .exif()
        .and_then(|exif| Orientation::from_exif_chunk(exif))
        .unwrap_or(Orientation::NoTransforms);

    let scaled =
        choose_scale(width, height).and_then(|scale| decode_scaled(&mut decoder, scale).ok());
    if let Some(image) = scaled {
        return Ok((image, orientation));
    }
    // Too small to reduce, or a kind of JPEG that cannot be.
    if pixels > MAX_PIXELS_FULL {
        return Err(RenderError::TooLarge);
    }
    let data = JpegDecoder::new_with_options(ZCursor::new(bytes), options)
        .decode()
        .map_err(invalid)?;
    Ok((rgb_image(width, height, data)?, orientation))
}

/// The strongest reduction whose short side still covers [`EDGE`]: the
/// thumbnail is a square, so the short side is what has to fill it.
fn choose_scale(width: usize, height: usize) -> Option<JpegScale> {
    let short = width.min(height);
    [JpegScale::Eighth, JpegScale::Quarter, JpegScale::Half]
        .into_iter()
        .find(|scale| (short * scale.numerator()).div_ceil(scale.denominator()) >= EDGE as usize)
}

fn decode_scaled(
    decoder: &mut JpegDecoder<ZCursor<&[u8]>>,
    scale: JpegScale,
) -> Result<DynamicImage, RenderError> {
    let unavailable = || RenderError::Invalid("no reduced-size decoding".to_string());
    let (width, height) = decoder.scaled_dimensions(scale).ok_or_else(unavailable)?;
    let size = decoder
        .scaled_output_buffer_size(scale)
        .ok_or_else(unavailable)?;
    let mut data = vec![0; size];
    decoder
        .decode_scaled_into(scale, &mut data)
        .map_err(|error| RenderError::Invalid(error.to_string()))?;
    rgb_image(width, height, data)
}

fn rgb_image(width: usize, height: usize, data: Vec<u8>) -> Result<DynamicImage, RenderError> {
    // JPEG sides are 16-bit numbers, so they fit.
    RgbImage::from_raw(width as u32, height as u32, data)
        .map(DynamicImage::ImageRgb8)
        .ok_or_else(|| RenderError::Invalid("unexpected image size".to_string()))
}

/// PNG, GIF (its first frame) and WebP.
fn decode_full(
    bytes: &[u8],
    format: ImageFormat,
) -> Result<(DynamicImage, Orientation), RenderError> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PIXELS_FULL as u32);
    limits.max_image_height = Some(MAX_PIXELS_FULL as u32);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    // Checked before any pixel is decoded.
    let (width, height) = decoder.dimensions();
    if u64::from(width) * u64::from(height) > MAX_PIXELS_FULL || decoder.total_bytes() > MAX_ALLOC {
        return Err(RenderError::TooLarge);
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    Ok((DynamicImage::from_decoder(decoder)?, orientation))
}

/// Cuts out the central square, scales it to [`EDGE`] and turns it upright.
/// Smaller images are never scaled up; the browser does that.
///
/// The thumbnail carries no EXIF, so the rotation has to be applied to the
/// pixels. The central square of a turned picture is the turned central
/// square, and turning the small result costs far less memory.
fn square(image: &DynamicImage, orientation: Orientation) -> DynamicImage {
    let (width, height) = (image.width(), image.height());
    let short = width.min(height);
    let mut square = if short >= EDGE {
        image.resize_to_fill(EDGE, EDGE, FilterType::Triangle)
    } else {
        image.crop_imm((width - short) / 2, (height - short) / 2, short, short)
    };
    square.apply_orientation(orientation);
    square
}

/// PNG if anything is see-through, else JPEG (several times smaller).
fn encode(image: &DynamicImage) -> Result<Thumb, RenderError> {
    let transparent = image
        .color()
        .has_alpha()
        .then(|| image.to_rgba8())
        .filter(|rgba| rgba.pixels().any(|pixel| pixel.0[3] < u8::MAX));
    let mut data = Vec::new();
    let kind = match &transparent {
        Some(rgba) => {
            PngEncoder::new(&mut data).write_image(
                rgba,
                rgba.width(),
                rgba.height(),
                ExtendedColorType::Rgba8,
            )?;
            Kind::Png
        }
        None => {
            image
                .to_rgb8()
                .write_with_encoder(JpegEncoder::new_with_quality(&mut data, JPEG_QUALITY))?;
            Kind::Jpeg
        }
    };
    if data.len() > MAX_OUTPUT_BYTES {
        return Err(RenderError::TooLarge);
    }
    Ok(Thumb { kind, data })
}

/// The fixtures in `tests/fixtures/thumbnails/` were made with Python (PIL
/// 12) from this script, run with the folder as its argument:
///
/// ```text
/// import struct, sys, zlib
/// from pathlib import Path
/// from PIL import Image, ImageDraw
///
/// out = Path(sys.argv[1])
/// BLUE, RED, GREEN = (40, 90, 160), (220, 30, 30), (30, 160, 60)
///
/// def photo(size=(1600, 1200)):
///     img = Image.new("RGB", size, BLUE)
///     ImageDraw.Draw(img).rectangle([0, 0, 399, 399], fill=RED)
///     return img
///
/// q = dict(quality=30, optimize=True)
/// exif = Image.Exif()
/// exif[0x0112] = 6
/// photo().save(out / "landscape.jpg", **q)
/// photo().save(out / "rotated6.jpg", exif=exif, **q)
/// photo().save(out / "progressive.jpg", progressive=True, **q)
/// photo((1024, 800)).convert("CMYK").save(out / "cmyk.jpg", **q)
/// photo().convert("L").save(out / "gray.jpg", **q)
///
/// alpha = Image.new("RGBA", (500, 500), RED + (255,))
/// ImageDraw.Draw(alpha).rectangle([0, 0, 499, 249], fill=(0, 0, 0, 0))
/// alpha.save(out / "alpha.png")
/// Image.new("RGBA", (500, 500), RED + (255,)).save(out / "opaque.png")
///
/// frames = [Image.new("RGB", (500, 500), c) for c in (RED, GREEN)]
/// frames[0].save(out / "anim.gif", save_all=True, append_images=frames[1:], duration=100)
/// Image.new("RGB", (500, 500), GREEN).save(out / "lossy.webp", quality=80)
/// Image.new("RGB", (500, 500), GREEN).save(out / "lossless.webp", lossless=True)
/// Image.new("RGB", (100, 60), GREEN).save(out / "small.png")
///
/// data = (out / "landscape.jpg").read_bytes()
/// (out / "truncated.jpg").write_bytes(data[: len(data) // 2])
///
/// def chunk(kind, body):
///     crc = struct.pack(">I", zlib.crc32(kind + body))
///     return struct.pack(">I", len(body)) + kind + body + crc
///
/// # A PNG claiming 100000 x 100000 pixels, with no pixel data.
/// (out / "huge-header.png").write_bytes(
///     b"\x89PNG\r\n\x1a\n"
///     + chunk(b"IHDR", struct.pack(">IIBBBBB", 100000, 100000, 8, 2, 0, 0, 0))
///     + chunk(b"IDAT", b"")
///     + chunk(b"IEND", b""))
/// ```
#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    macro_rules! fixture {
        ($name:literal) => {
            include_bytes!(concat!("../../tests/fixtures/thumbnails/", $name))
        };
    }

    const RED: Rgb<u8> = Rgb([220, 30, 30]);
    const BLUE: Rgb<u8> = Rgb([40, 90, 160]);
    const GREEN: Rgb<u8> = Rgb([30, 160, 60]);

    fn thumb(bytes: &[u8]) -> (Kind, RgbImage) {
        let thumb = make(bytes).expect("a thumbnail");
        let image = image::load_from_memory(&thumb.data).expect("a readable thumbnail");
        (thumb.kind, image.to_rgb8())
    }

    /// Whether the pixel has the colour, allowing for compression noise.
    #[track_caller]
    fn assert_colour(image: &RgbImage, x: u32, y: u32, expected: Rgb<u8>) {
        let found = *image.get_pixel(x, y);
        let close = found
            .0
            .iter()
            .zip(expected.0)
            .all(|(a, b)| a.abs_diff(b) <= 32);
        assert!(close, "pixel {x},{y} is {found:?}, expected {expected:?}");
    }

    #[test]
    fn picks_the_strongest_reduction_that_still_covers_the_square() {
        assert_eq!(choose_scale(1600, 1200), Some(JpegScale::Half));
        assert_eq!(choose_scale(4000, 3000), Some(JpegScale::Quarter));
        assert_eq!(choose_scale(3000, 4000), Some(JpegScale::Quarter));
        assert_eq!(choose_scale(12000, 9000), Some(JpegScale::Eighth));
        assert_eq!(choose_scale(767, 5000), Some(JpegScale::Half));
        assert_eq!(choose_scale(700, 700), None);
    }

    #[test]
    fn jpeg_is_cropped_to_a_square_jpeg() {
        let (kind, image) = thumb(fixture!("landscape.jpg"));
        assert_eq!(kind, Kind::Jpeg);
        assert_eq!(image.dimensions(), (EDGE, EDGE));
        assert_colour(&image, 20, 20, RED);
        assert_colour(&image, EDGE - 20, 20, BLUE);
        assert_colour(&image, 20, EDGE - 20, BLUE);
    }

    #[test]
    fn jpeg_is_decoded_at_a_reduced_size() {
        for bytes in [
            &fixture!("landscape.jpg")[..],
            &fixture!("progressive.jpg")[..],
        ] {
            let (image, _) = decode_jpeg(bytes).unwrap();
            assert_eq!((image.width(), image.height()), (800, 600));
        }
    }

    #[test]
    fn exif_orientation_is_applied() {
        // Orientation 6: turn a quarter clockwise, so the red corner moves
        // from the top left to the top right.
        let (_, image) = thumb(fixture!("rotated6.jpg"));
        assert_colour(&image, EDGE - 20, 20, RED);
        assert_colour(&image, 20, 20, BLUE);
    }

    #[test]
    fn progressive_cmyk_and_gray_jpegs_come_out_as_rgb() {
        let (_, image) = thumb(fixture!("progressive.jpg"));
        assert_colour(&image, 20, 20, RED);
        assert_colour(&image, EDGE - 20, 20, BLUE);

        let (_, image) = thumb(fixture!("cmyk.jpg"));
        assert_colour(&image, 20, 20, RED);
        assert_colour(&image, EDGE - 20, 20, BLUE);

        let (kind, image) = thumb(fixture!("gray.jpg"));
        assert_eq!((kind, image.dimensions()), (Kind::Jpeg, (EDGE, EDGE)));
        let pixel = image.get_pixel(EDGE - 20, 20);
        assert!(pixel[0] == pixel[1] && pixel[1] == pixel[2]);
    }

    #[test]
    fn transparency_is_kept_as_png() {
        let thumb = make(fixture!("alpha.png")).unwrap();
        assert_eq!(thumb.kind, Kind::Png);
        let image = image::load_from_memory(&thumb.data).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (EDGE, EDGE));
        assert_eq!(image.get_pixel(20, 20)[3], 0);
        assert_eq!(image.get_pixel(20, EDGE - 20)[3], 255);
    }

    #[test]
    fn an_alpha_channel_without_transparency_becomes_jpeg() {
        let (kind, image) = thumb(fixture!("opaque.png"));
        assert_eq!(kind, Kind::Jpeg);
        assert_colour(&image, 20, 20, RED);
    }

    #[test]
    fn gif_shows_the_first_frame() {
        let (_, image) = thumb(fixture!("anim.gif"));
        assert_colour(&image, EDGE / 2, EDGE / 2, RED);
    }

    #[test]
    fn webp_lossy_and_lossless_decode() {
        for bytes in [&fixture!("lossy.webp")[..], &fixture!("lossless.webp")[..]] {
            let (_, image) = thumb(bytes);
            assert_eq!(image.dimensions(), (EDGE, EDGE));
            assert_colour(&image, EDGE / 2, EDGE / 2, GREEN);
        }
    }

    #[test]
    fn small_images_are_not_scaled_up() {
        let (_, image) = thumb(fixture!("small.png"));
        assert_eq!(image.dimensions(), (60, 60));
    }

    #[test]
    fn truncated_jpeg_does_not_panic() {
        match make(fixture!("truncated.jpg")) {
            Ok(_) | Err(RenderError::Invalid(_)) => {}
            Err(other) => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn huge_images_are_refused_before_decoding() {
        assert!(matches!(
            make(fixture!("huge-header.png")),
            Err(RenderError::TooLarge)
        ));
    }

    /// `jpeg` with the size in its frame header replaced.
    fn claiming_size(jpeg: &[u8], width: u16, height: u16) -> Vec<u8> {
        let mut bytes = jpeg.to_vec();
        let start = bytes
            .windows(2)
            .position(|pair| pair[0] == 0xFF && (pair[1] == 0xC0 || pair[1] == 0xC2))
            .expect("a frame header");
        // Marker (2), length (2), precision (1), height (2), width (2).
        bytes[start + 5..start + 7].copy_from_slice(&height.to_be_bytes());
        bytes[start + 7..start + 9].copy_from_slice(&width.to_be_bytes());
        bytes
    }

    #[test]
    fn huge_jpegs_are_refused_before_decoding() {
        // 225 megapixels: too large at any scale.
        let huge = claiming_size(fixture!("landscape.jpg"), 15000, 15000);
        assert!(matches!(make(&huge), Err(RenderError::TooLarge)));
        // 36 megapixels: fine at a reduced size, but not for a progressive
        // file, which is held in memory whole.
        let large = claiming_size(fixture!("progressive.jpg"), 6000, 6000);
        assert!(matches!(make(&large), Err(RenderError::TooLarge)));
    }

    #[test]
    fn other_content_is_unsupported() {
        for bytes in [&b""[..], b"hello", b"BM\0\0\0\0\0\0"] {
            assert!(matches!(make(bytes), Err(RenderError::Unsupported)));
        }
    }
}
