//! A server icon's picture from an image file the owner picked: scaled to
//! a 128-pixel square, cropped around its centre, as an eight-bit PNG the
//! server accepts (the GPUI app's format).

use std::io::Cursor;

/// The side of a stored picture.
const SIDE: u32 = 128;
/// The largest image file accepted before scaling it down.
pub const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;

/// Why a larger file is refused.
pub const TOO_LARGE: &str = "Choose an image smaller than 32 MB.";

/// The picture made from an image file's bytes.
pub fn square(bytes: &[u8]) -> Result<Vec<u8>, String> {
    if bytes.len() as u64 > MAX_SOURCE_BYTES {
        return Err(TOO_LARGE.into());
    }
    from_bytes(bytes)
}

fn from_bytes(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let decoded = image::load_from_memory(bytes)
        .map_err(|err| format!("This file is not an image the app can read. {err}"))?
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
        let refused = from_bytes(b"not an image").unwrap_err();
        assert!(
            refused.starts_with("This file is not an image the app can read. "),
            "{refused}"
        );
    }
}
