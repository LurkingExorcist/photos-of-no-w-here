/// Sums `src` (`w * h` cells of `D` numbers) over a square window of radius `r`.
pub fn box_sum<const D: usize>(src: &[[f32; D]], w: usize, h: usize, r: usize) -> Vec<[f32; D]> {
    let mut rows = vec![[0f32; D]; src.len()];
    for y in 0..h {
        slide(w, r, |x| src[y * w + x], |x, sum| rows[y * w + x] = sum);
    }
    let mut out = vec![[0f32; D]; src.len()];
    for x in 0..w {
        slide(h, r, |y| rows[y * w + x], |y, sum| out[y * w + x] = sum);
    }
    out
}

fn slide<const D: usize>(
    len: usize,
    r: usize,
    get: impl Fn(usize) -> [f32; D],
    mut set: impl FnMut(usize, [f32; D]),
) {
    let mut sum = [0f64; D];
    let add = |i: usize, sign: f64, sum: &mut [f64; D]| {
        for (s, v) in sum.iter_mut().zip(get(i)) {
            *s += sign * v as f64;
        }
    };
    for i in 0..r.min(len) {
        add(i, 1.0, &mut sum);
    }
    for i in 0..len {
        if i + r < len {
            add(i + r, 1.0, &mut sum);
        }
        if i > r {
            add(i - r - 1, -1.0, &mut sum);
        }
        set(i, sum.map(|v| v as f32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_direct_sum() {
        let (w, h) = (7usize, 5usize);
        let src: Vec<[f32; 1]> = (0..w * h).map(|i| [(i * i % 11) as f32]).collect();
        for r in [1, 2, 9] {
            let out = box_sum(&src, w, h, r);
            for y in 0..h {
                for x in 0..w {
                    let direct: f32 = (0..w * h)
                        .filter(|i| (i % w).abs_diff(x) <= r && (i / w).abs_diff(y) <= r)
                        .map(|i| src[i][0])
                        .sum();
                    assert_eq!(out[y * w + x][0], direct);
                }
            }
        }
    }
}
