const TILES: usize = 4;
/// How much the position of colours inside a photo matters compared to its mean colour.
const COMPOSITION: f32 = 0.175;
const CHROMA: f32 = 2.0;

pub(crate) const LOOK: usize = 3 + TILES * TILES * 3;

/// Mean OKLab colour followed by how each part of the photo differs from it.
pub type Look = [f32; LOOK];

/// Describes a square RGBA image. `side` must be a multiple of 4.
pub fn describe(rgba: &[u8], side: usize) -> Look {
    assert_eq!(rgba.len(), side * side * 4, "expected a square RGBA image");
    assert!(
        side > 0 && side.is_multiple_of(TILES),
        "side must be a multiple of {TILES}"
    );

    let linear: [f32; 256] = std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let mut tiles = [[0f64; 3]; TILES * TILES];
    for (i, px) in rgba.chunks_exact(4).enumerate() {
        let (x, y) = (i % side, i / side);
        let lab = oklab([px[0], px[1], px[2]].map(|c| linear[c as usize]));
        let tile = &mut tiles[y * TILES / side * TILES + x * TILES / side];
        for (sum, v) in tile.iter_mut().zip(lab) {
            *sum += v as f64;
        }
    }

    let per_tile = (side * side / (TILES * TILES)) as f64;
    let mut look = [0f32; LOOK];
    for tile in &mut tiles {
        for (k, v) in tile.iter_mut().enumerate() {
            *v /= per_tile;
            look[k] += (*v / (TILES * TILES) as f64) as f32;
        }
    }
    let mean = [look[0], look[1], look[2]];
    for (out, tile) in look[3..].chunks_exact_mut(3).zip(&tiles) {
        for k in 0..3 {
            out[k] = (tile[k] as f32 - mean[k]) * COMPOSITION;
        }
    }
    look
}

fn oklab([r, g, b]: [f32; 3]) -> [f32; 3] {
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        CHROMA * (1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s),
        CHROMA * (0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s),
    ]
}
