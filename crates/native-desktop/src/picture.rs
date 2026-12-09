//! A server icon's picture from an image file the owner picked: scaled to
//! a 128-pixel square, cropped around its centre, as an eight-bit PNG the
//! server accepts (the GPUI app's format).

use std::io::Cursor;

/// The side of a stored picture.
const SIDE: u32 = 128;
/// The largest image file accepted before scaling it down.
const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;

/// The picture made from the image file at `path`.
pub fn square(path: &std::path::Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path)
        .map_err(|err| format!("Cannot read {}: {err}", path.display()))?
        .len();
    if size > MAX_SOURCE_BYTES {
        return Err("This image is too large. Pick one under 32 MB.".into());
    }
    let bytes =
        std::fs::read(path).map_err(|err| format!("Cannot read {}: {err}", path.display()))?;
    from_bytes(&bytes)
}

fn from_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|err| format!("This file is not an image this app can read: {err}"))?
        .resize_to_fill(SIDE, SIDE, image::imageops::FilterType::Lanczos3);
    let mut png = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(decoded.into_rgba8())
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|err| err.to_string())?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_image_becomes_a_128_pixel_square_png() {
        let mut source = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb16(300, 200)
            .write_to(&mut source, image::ImageFormat::Png)
            .unwrap();
        let png = from_bytes(&source.into_inner()).unwrap();
        let decoded = image::load_from_memory(&png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (128, 128));
        assert_eq!(decoded.color(), image::ColorType::Rgba8);
        assert!(from_bytes(b"not an image").is_err());
    }
}
