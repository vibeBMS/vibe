//! Image files decoded to RGBA (an animated one with all its frames).

use crate::formats::fits;
use image::DynamicImage;

/// The decoded pixels (bytes) a set of images loaded together, a skin's,
/// takes at most, as [`crate::formats::MAX_PIXELS`] is for one of them:
/// the images past it are left out. A skin of many sheets at 2048×2048 or
/// 4096×4096 takes tens to hundreds of megabytes; this is 32 of the larger
/// (a quarter of it where memory is short).
pub const MAX_SET_BYTES: usize = if super::SMALL { 512 << 20 } else { 2 << 30 };

/// An image file's pixels (`w`×`h` RGBA; an animation's first frame) and,
/// if it is animated, its frames.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
    pub anim: Option<super::anim::Animation>,
}

/// An image file, animated GIF / WebP / APNG with its frames, each frame
/// passed through `key` (transparency keys such as `key_black`).
pub fn load_picture(path: &std::path::Path, key: &dyn Fn(&mut [u8])) -> Option<Picture> {
    let bytes = match crate::platform::vfs::read_shared(path) {
        Ok(b) => b,
        Err(e) => {
            log::debug!("image {}: {e}", path.display());
            return None;
        }
    };
    load_picture_bytes(&bytes, key)
}

pub fn load_picture_bytes(bytes: &[u8], key: &dyn Fn(&mut [u8])) -> Option<Picture> {
    if let Some(a) = super::anim::decode(bytes, key) {
        return Some(Picture {
            w: a.w,
            h: a.h,
            px: a.frame(0).to_vec(),
            anim: Some(a),
        });
    }
    let (w, h, mut px) = load_rgba_bytes(bytes)?;
    key(&mut px);
    Some(Picture {
        w,
        h,
        px,
        anim: None,
    })
}

/// Pure black made transparent (the BMS BGA layer convention).
pub fn key_black(px: &mut [u8]) {
    for p in px.as_chunks_mut::<4>().0 {
        if p[..3] == [0, 0, 0] {
            p[3] = 0;
        }
    }
}

/// `bytes` decoded as `format` (`None`: the one its signature says), if
/// the size in its header [`fits`].
fn decode(bytes: &[u8], format: Option<image::ImageFormat>) -> image::ImageResult<DynamicImage> {
    use image::error::{ImageError, LimitError, LimitErrorKind};
    use image::ImageDecoder;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes));
    match format {
        Some(f) => reader.set_format(f),
        None => reader = reader.with_guessed_format()?,
    }
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    if !fits(w, h) {
        let kind = LimitErrorKind::DimensionError;
        return Err(ImageError::Limits(LimitError::from_kind(kind)));
    }
    DynamicImage::from_decoder(decoder)
}

/// An image (an animation's first frame), DDS and CIM too.
fn load_rgba_bytes(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    if bytes.starts_with(b"DDS ") {
        return crate::formats::dds::decode(bytes);
    }
    if let Some(img) = crate::formats::cim::decode(bytes) {
        return Some(img);
    }
    // TGA has no signature to recognise it by
    let tga = Some(image::ImageFormat::Tga);
    let img = match decode(bytes, None).or_else(|e| decode(bytes, tga).map_err(|_| e)) {
        Ok(i) => i,
        Err(e) => {
            log::debug!("image decode: {e}");
            return None;
        }
    };
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    Some((w, h, rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::MAX_SIDE;

    fn grey_png(w: u32, h: u32) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::GrayImage::new(w, h)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn an_image_past_the_limits_is_not_decoded() {
        assert!(fits(MAX_SIDE, 4096) && fits(8192, 8192));
        assert!(!fits(MAX_SIDE + 1, 1) && !fits(1, MAX_SIDE + 1));
        // few bytes of file, and more pixels than any image has
        assert!(!fits(8192, 8193) && !fits(23_170, 23_170));
        let ok = load_picture_bytes(&grey_png(MAX_SIDE, 1), &|_| {}).unwrap();
        assert_eq!(
            (ok.w, ok.h, ok.px.len()),
            (MAX_SIDE, 1, MAX_SIDE as usize * 4)
        );
        assert!(load_picture_bytes(&grey_png(MAX_SIDE + 1, 1), &|_| {}).is_none());
        assert!(load_picture_bytes(&grey_png(1, MAX_SIDE + 1), &|_| {}).is_none());
    }
}
