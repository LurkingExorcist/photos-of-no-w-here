//! Everything that leaves the server is re-encoded, so no EXIF data gets published.

use std::io::Cursor;
use std::path::Path;

use anyhow::Result;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImage, ImageDecoder, ImageReader, RgbImage};
use layout::Look;
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};

pub const THUMB: u32 = 512;
const FULL: u32 = 1440;
const LOOK: u32 = 64;

/// Saves the photo for viewing and its square thumbnail, returns how it looks.
pub fn import(bytes: &[u8], full: &Path, thumb: &Path) -> Result<Look> {
    let mut decoder = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let profile = decoder.icc_profile().ok().flatten();
    let mut photo = DynamicImage::from_decoder(decoder)?;
    photo.apply_orientation(orientation);
    let mut photo = photo.into_rgb8();
    if let Some(converted) = profile.and_then(|profile| to_srgb(&photo, &profile)) {
        photo = converted;
    }
    let photo = DynamicImage::ImageRgb8(photo);

    let square = photo.resize_to_fill(THUMB, THUMB, FilterType::Triangle);
    save(square.as_rgb8().expect("photo is RGB"), thumb, 85)?;
    let viewed = if photo.width().max(photo.height()) > FULL {
        photo.resize(FULL, FULL, FilterType::Lanczos3)
    } else {
        photo
    };
    save(viewed.as_rgb8().expect("photo is RGB"), full, 88)?;
    let small = square.resize_exact(LOOK, LOOK, FilterType::Triangle).into_rgba8();
    Ok(layout::describe(&small, LOOK as usize))
}

/// Published pictures carry no colour profile, so their colours have to be sRGB.
/// `None` means that the profile is broken or does not describe RGB pixels.
fn to_srgb(photo: &RgbImage, profile: &[u8]) -> Option<RgbImage> {
    let profile = ColorProfile::new_from_slice(profile).ok()?;
    if profile.color_space != DataColorSpace::Rgb {
        return None;
    }
    let srgb = ColorProfile::new_srgb();
    let transform =
        profile.create_transform_8bit(Layout::Rgb, &srgb, Layout::Rgb, TransformOptions::default()).ok()?;
    let mut converted = RgbImage::new(photo.width(), photo.height());
    transform.transform(photo, &mut converted).ok()?;
    Some(converted)
}

pub fn save(image: &RgbImage, path: &Path, quality: u8) -> Result<()> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality).encode_image(image)?;
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Puts square pictures of `size` pixels on one tile that is `cells * size` wide.
pub fn tile<'a>(
    cells: u32,
    size: u32,
    pictures: impl Iterator<Item = (u32, u32, &'a RgbImage)>,
) -> Result<RgbImage> {
    let mut tile = RgbImage::new(cells * size, cells * size);
    for (x, y, picture) in pictures {
        tile.copy_from(picture, x * size, y * size)?;
    }
    Ok(tile)
}

pub fn shrink(image: &RgbImage, size: u32) -> RgbImage {
    image::imageops::resize(image, size, size, FilterType::Triangle)
}

#[cfg(test)]
mod tests {
    use image::{ImageEncoder, Rgb};

    use super::*;

    fn imported(profile: Option<Vec<u8>>) -> [u8; 3] {
        let mut bytes = Vec::new();
        let mut encoder = JpegEncoder::new_with_quality(&mut bytes, 100);
        if let Some(profile) = profile {
            encoder.set_icc_profile(profile).unwrap();
        }
        encoder.encode_image(&RgbImage::from_pixel(64, 64, Rgb([200, 100, 50]))).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (full, thumb) = (dir.path().join("full.jpg"), dir.path().join("thumb.jpg"));
        import(&bytes, &full, &thumb).unwrap();
        image::open(full).unwrap().into_rgb8().get_pixel(32, 32).0
    }

    fn close(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3)
    }

    #[test]
    fn wide_gamut_photos_become_srgb() {
        let p3 = ColorProfile::new_display_p3().encode().unwrap();
        // Computed with the Display P3 and sRGB matrices: the same colour needs a stronger red in sRGB.
        let colour = imported(Some(p3));
        assert!(close(colour, [215, 94, 32]), "{colour:?}");
    }

    #[test]
    fn other_photos_keep_their_colours() {
        for profile in [None, Some(ColorProfile::new_srgb().encode().unwrap()), Some(b"broken".to_vec())] {
            let colour = imported(profile);
            assert!(close(colour, [200, 100, 50]), "{colour:?}");
        }
    }
}
