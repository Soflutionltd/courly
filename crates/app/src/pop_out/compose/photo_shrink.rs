//! Outbound photo shrinking for the compose attachment list.
//!
//! When the user attaches large JPEG, PNG or WebP photos whose longest side
//! exceeds `SHRINK_PHOTO_MAX_DIM` (1600 px), the compose window offers a
//! "Shrink photos" toggle. Turning it on resizes qualifying photos down to
//! 1600 px on the longest side, applies EXIF orientation, strips camera
//! metadata (GPS, EXIF), and re-encodes JPEGs at quality 85 while preserving
//! the original bytes so turning the toggle back off restores full size.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

/// Longest side (in pixels) above which an attached photo is offered for shrinking.
pub(crate) const SHRINK_PHOTO_MAX_DIM: u32 = 1600;

/// JPEG quality used when re-encoding shrunk photos.
const SHRINK_JPEG_QUALITY: u8 = 85;

/// Guard against decompression bombs (100 megapixels).
const MAX_DECODE_PIXELS: u64 = 100_000_000;

/// Detect a shrink-eligible image format from MIME type or filename.
fn photo_format(mime_type: &str, name: &str) -> Option<ImageFormat> {
    let mime = mime_type.to_ascii_lowercase();
    if mime == "image/jpeg" || mime == "image/jpg" {
        return Some(ImageFormat::Jpeg);
    }
    if mime == "image/png" {
        return Some(ImageFormat::Png);
    }
    if mime == "image/webp" {
        return Some(ImageFormat::WebP);
    }
    let ext = name.rsplit('.').next()?.to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => Some(ImageFormat::Jpeg),
        "png" => Some(ImageFormat::Png),
        "webp" => Some(ImageFormat::WebP),
        _ => None,
    }
}

/// Fast header-only check: true when the attachment is a JPEG/PNG/WebP photo
/// whose longest dimension exceeds `SHRINK_PHOTO_MAX_DIM`.
pub(crate) fn is_shrinkable_photo(mime_type: &str, name: &str, bytes: &[u8]) -> bool {
    let Some(fmt) = photo_format(mime_type, name) else {
        return false;
    };
    let Ok((w, h)) = ImageReader::with_format(Cursor::new(bytes), fmt).into_dimensions() else {
        return false;
    };
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS {
        return false;
    }
    w.max(h) > SHRINK_PHOTO_MAX_DIM
}

/// Resize an oversized photo to at most `SHRINK_PHOTO_MAX_DIM` on its longest
/// side, honouring EXIF orientation and stripping camera metadata.
///
/// Returns `Some(shrunk_bytes)` only when the re-encoded image is strictly
/// smaller than `bytes`.
pub(crate) fn shrink_photo_bytes(mime_type: &str, name: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    let fmt = photo_format(mime_type, name)?;
    let (w, h) = ImageReader::with_format(Cursor::new(bytes), fmt)
        .into_dimensions()
        .ok()?;
    if u64::from(w) * u64::from(h) > MAX_DECODE_PIXELS || w.max(h) <= SHRINK_PHOTO_MAX_DIM {
        return None;
    }

    let mut decoder = ImageReader::with_format(Cursor::new(bytes), fmt)
        .into_decoder()
        .ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(orientation);

    let resized = img.resize(
        SHRINK_PHOTO_MAX_DIM,
        SHRINK_PHOTO_MAX_DIM,
        FilterType::Lanczos3,
    );

    let encoded = match fmt {
        ImageFormat::Png => {
            let mut out = Cursor::new(Vec::new());
            resized.write_to(&mut out, ImageFormat::Png).ok()?;
            out.into_inner()
        }
        ImageFormat::Jpeg | ImageFormat::WebP => {
            let rgb = resized.to_rgb8();
            let mut out = Vec::new();
            let mut encoder = JpegEncoder::new_with_quality(&mut out, SHRINK_JPEG_QUALITY);
            encoder.encode_image(&rgb).ok()?;
            out
        }
        _ => return None,
    };

    if encoded.len() < bytes.len() {
        Some(encoded)
    } else {
        None
    }
}

/// Content key for caching shrunk bytes independently of attachment list order.
pub(crate) fn photo_cache_key(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

/// Format a byte count into a short human-readable string (e.g. `1.4 MB`, `620 KB`).
pub(crate) fn format_size_short(bytes: usize) -> String {
    if bytes < 1024 {
        rust_i18n::t!("compose.size_bytes", size = bytes).into_owned()
    } else if bytes < 1024 * 1024 {
        let size = format!("{:.0}", bytes as f64 / 1024.0);
        rust_i18n::t!("compose.size_kb", size = size).into_owned()
    } else {
        let size = format!("{:.1}", bytes as f64 / (1024.0 * 1024.0));
        rust_i18n::t!("compose.size_mb", size = size).into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgb};

    fn make_jpeg(w: u32, h: u32, quality: u8) -> Vec<u8> {
        let buf: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::from_fn(w, h, |x, y| {
            let r = u8::try_from((x * 7 + y * 3) % 256).expect("mod 256 fits in u8");
            let g = u8::try_from((x * 11 + y * 5) % 256).expect("mod 256 fits in u8");
            let b = u8::try_from((x * 13 + y * 17) % 256).expect("mod 256 fits in u8");
            Rgb([r, g, b])
        });
        let mut out = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut out, quality);
        enc.encode_image(&buf).expect("encode jpeg");
        out
    }

    #[test]
    fn oversized_jpeg_is_detected_and_shrunk_to_1600px() {
        let big = make_jpeg(2400, 1800, 95);
        assert!(is_shrinkable_photo("image/jpeg", "holiday.jpg", &big));

        let shrunk = shrink_photo_bytes("image/jpeg", "holiday.jpg", &big)
            .expect("oversized photo should shrink");
        assert!(shrunk.len() < big.len());

        let (w, h) = ImageReader::with_format(Cursor::new(&shrunk), ImageFormat::Jpeg)
            .into_dimensions()
            .expect("decode shrunk dims");
        assert_eq!(w, 1600);
        assert_eq!(h, 1200);
    }

    #[test]
    fn small_jpeg_and_non_images_are_not_shrinkable() {
        let small = make_jpeg(800, 600, 90);
        assert!(!is_shrinkable_photo("image/jpeg", "small.jpg", &small));
        assert!(shrink_photo_bytes("image/jpeg", "small.jpg", &small).is_none());

        assert!(!is_shrinkable_photo(
            "application/pdf",
            "doc.pdf",
            b"%PDF-1.7"
        ));
    }
}
