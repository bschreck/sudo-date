// Implements 13:3:1g — HEIC and HEIF uploads are converted to JPEG the moment they arrive, so the safety check
// (13:3:1b), size limits, storage and drawing only ever see PNG, JPEG or WebP. Decoded by the pure-Rust `heic-rs`
// (no C library in the distroless image, no `unsafe`), turned upright by the file's own `irot`/`imir`.
use std::io::Cursor;

/// A HEIC over this many pixels is refused before any pixel is decoded (a 48 MP iPhone photo fits).
pub const MAX_PIXELS: u64 = 50_000_000;
/// A HEIC wider or taller than this is refused before decoding.
pub const MAX_SIDE: u32 = 16_384;
/// The converted JPEG's longer side is at most this.
pub const MAX_OUTPUT_SIDE: u32 = 4096;
const JPEG_QUALITY: u8 = 88;

/// Major brands that mark an ISOBMFF file as a HEIF still image.
const BRANDS: [&[u8; 4]; 9] = [b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx", b"mif1", b"msf1", b"heif"];

/// True when the bytes start like a HEIC or HEIF file (`ftyp` box with a HEIF major brand).
pub fn is_heif(b: &[u8]) -> bool {
    b.len() >= 12 && &b[4..8] == b"ftyp" && BRANDS.iter().any(|br| &b[8..12] == *br)
}

pub const UNREADABLE: &str = "could not read this HEIC image";

/// Decodes a HEIC, applies its rotation and mirror, scales it to at most [`MAX_OUTPUT_SIDE`] and encodes a JPEG.
/// Blocking and CPU-heavy: call [`to_jpeg`] from async code.
pub fn to_jpeg_blocking(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let info = heic_rs::probe(bytes).map_err(|_| UNREADABLE.to_string())?;
    let too_big = |w: u32, h: u32| w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS;
    if too_big(info.width, info.height) || too_big(info.coded_width, info.coded_height) {
        return Err(format!(
            "this HEIC image is too large ({} by {} px; at most {} megapixels)",
            info.width,
            info.height,
            MAX_PIXELS / 1_000_000
        ));
    }
    let opts = heic_rs::DecodeOptions::default()
        .with_layout(heic_rs::PixelLayout::Rgb8)
        .with_max_pixels(Some(MAX_PIXELS))
        .with_transforms(true)
        .with_alpha(false);
    let img = heic_rs::decode(bytes, &opts).map_err(|_| UNREADABLE.to_string())?;
    let rgb = image::RgbImage::from_raw(img.width, img.height, img.data).ok_or_else(|| UNREADABLE.to_string())?;
    let mut rgb = image::DynamicImage::ImageRgb8(rgb);
    if rgb.width().max(rgb.height()) > MAX_OUTPUT_SIDE {
        rgb = rgb.resize(MAX_OUTPUT_SIDE, MAX_OUTPUT_SIDE, image::imageops::FilterType::Triangle);
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), JPEG_QUALITY)
        .encode_image(&rgb)
        .map_err(|_| "could not convert the HEIC image".to_string())?;
    Ok(out)
}

/// One HEIC decode at a time per server: a 48 MP photo needs a few hundred MB while it is decoded.
static DECODES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// [`to_jpeg_blocking`] off the async runtime, one at a time.
pub async fn to_jpeg(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let _permit = DECODES.acquire().await.map_err(|_| UNREADABLE.to_string())?;
    tokio::task::spawn_blocking(move || to_jpeg_blocking(&bytes))
        .await
        .map_err(|_| UNREADABLE.to_string())?
}

/// The upload as a PNG, JPEG or WebP with its media type: a HEIC is converted to JPEG, anything else is sniffed
/// (13:3:1c). Errors are fit to show the uploader.
pub async fn normalize(bytes: Vec<u8>) -> Result<(Vec<u8>, &'static str), String> {
    if is_heif(&bytes) {
        return Ok((to_jpeg(bytes).await?, "image/jpeg"));
    }
    match crate::characters::sniff_image(&bytes) {
        Some(mt) => Ok((bytes, mt)),
        None => Err(crate::characters::FORMATS_ERROR.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brands() {
        let mk = |brand: &[u8; 4]| [b"\0\0\0\x18ftyp".as_slice(), brand.as_slice(), b"\0\0\0\0mif1".as_slice()].concat();
        assert!(is_heif(&mk(b"heic")));
        assert!(is_heif(&mk(b"mif1")));
        assert!(!is_heif(&mk(b"avif")));
        assert!(!is_heif(&mk(b"isom")));
        assert!(!is_heif(b"\x89PNG\r\n\x1a\n...."));
    }

    #[test]
    fn garbage_heic_is_an_error_not_a_panic() {
        let mut b = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic".to_vec();
        b.extend(std::iter::repeat_n(0xAB, 4096));
        assert_eq!(to_jpeg_blocking(&b).unwrap_err(), UNREADABLE);
    }
}
