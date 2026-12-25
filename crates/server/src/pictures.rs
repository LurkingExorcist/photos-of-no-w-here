//! Everything that leaves the server is re-encoded, so no EXIF data gets published.

use std::io::Cursor;
use std::path::Path;

use anyhow::Result;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, GenericImage, ImageDecoder, ImageReader, RgbImage};
use layout::Look;

pub const THUMB: u32 = 512;
const FULL: u32 = 1440;
const LOOK: u32 = 64;

/// Saves the photo for viewing and its square thumbnail, returns how it looks.
pub fn import(bytes: &[u8], full: &Path, thumb: &Path) -> Result<Look> {
    let mut decoder = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut photo = DynamicImage::from_decoder(decoder)?;
    photo.apply_orientation(orientation);
    let photo = DynamicImage::ImageRgb8(photo.into_rgb8());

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
