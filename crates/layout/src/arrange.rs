use crate::assign::assign;
use crate::blur::box_sum;
use crate::features::LOOK;
use crate::rng::Rng;
use crate::{Cell, Photo};

const D: usize = LOOK + 1;
type Point = [f32; D];

/// Photos are reassigned in groups of this size; bigger groups are slower and no better.
const GROUP: usize = 64;
const PASSES: usize = 6;
const COOLING: f32 = 0.9;
/// Above this blur radius the map is still being sorted globally, so groups are random.
const GLOBAL_RADIUS: f32 = 12.0;
/// How far around a new photo existing ones may be rearranged.
const EXTEND_RADIUS: f32 = 3.0;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// 0 ignores time, 1 makes it dominate colour.
    pub time_weight: f32,
    pub seed: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            time_weight: 0.4,
            seed: 1,
        }
    }
}

/// Arranges all photos from scratch. `result[i]` is the photo that goes to `cells[i]`.
///
/// `progress` gets the current order and the finished share from 0 to 1.
pub fn arrange(
    photos: &[Photo],
    cells: &[Cell],
    options: Options,
    progress: impl FnMut(&[usize], f32),
) -> Vec<usize> {
    let mut rng = Rng::new(options.seed);
    let mut order: Vec<usize> = (0..photos.len()).collect();
    rng.shuffle(&mut order);
    let side = Grid::new(cells).longest_side() as f32;
    sort(photos, cells, order, side / 2.0, options, rng, progress)
}

/// Adds the photos missing from `order` to the new `cells` at its end, moving the photos
/// that are already on the map as little as possible.
pub fn extend(photos: &[Photo], cells: &[Cell], order: &[usize], options: Options) -> Vec<usize> {
    let mut placed = vec![false; photos.len()];
    for &photo in order {
        placed[photo] = true;
    }
    let mut order = order.to_vec();
    order.extend((0..photos.len()).filter(|&photo| !placed[photo]));
    let rng = Rng::new(options.seed);
    sort(photos, cells, order, EXTEND_RADIUS, options, rng, |_, _| {})
}

fn sort(
    photos: &[Photo],
    cells: &[Cell],
    mut order: Vec<usize>,
    mut radius: f32,
    options: Options,
    mut rng: Rng,
    mut progress: impl FnMut(&[usize], f32),
) -> Vec<usize> {
    assert_eq!(
        cells.len(),
        photos.len(),
        "every photo needs exactly one cell"
    );
    assert_eq!(order.len(), photos.len(), "a photo is placed twice");
    if photos.len() < 2 {
        return order;
    }

    let points = points(photos, options.time_weight);
    let grid = Grid::new(cells);
    let mut index: Vec<usize> = (0..cells.len()).collect();
    let steps = ((1.0 / radius.max(1.0)).ln() / COOLING.ln()).ceil() as usize + 1;
    for step in 0..steps {
        let targets = grid.blurred(&points, &order, radius.max(1.0) as usize);
        for pass in 0..PASSES {
            rng.shuffle(&mut index);
            if radius <= GLOBAL_RADIUS && pass % 2 == 0 {
                grid.group_neighbours(&mut index, &mut rng);
            }
            reassign(&mut order, &index, &points, &targets);
        }
        radius *= COOLING;
        progress(&order, (step + 1) as f32 / steps as f32);
    }
    order
}

fn points(photos: &[Photo], time_weight: f32) -> Vec<Point> {
    let first = photos.iter().map(|p| p.taken_at).min().unwrap_or(0);
    let last = photos.iter().map(|p| p.taken_at).max().unwrap_or(0);
    let span = (last - first).max(1) as f64;
    photos
        .iter()
        .map(|photo| {
            let mut point = [0f32; D];
            point[..LOOK].copy_from_slice(&photo.look);
            point[LOOK] = time_weight * ((photo.taken_at - first) as f64 / span) as f32;
            point
        })
        .collect()
}

fn reassign(order: &mut [usize], index: &[usize], points: &[Point], targets: &[Point]) {
    let solve = |group: &[usize]| -> Vec<(usize, usize)> {
        let n = group.len();
        let mut cost = Vec::with_capacity(n * n);
        for &photo_at in group {
            let photo = &points[order[photo_at]];
            cost.extend(group.iter().map(|&cell| distance(photo, &targets[cell])));
        }
        let rows = assign(&cost, n);
        rows.into_iter()
            .enumerate()
            .map(|(col, row)| (group[col], order[group[row]]))
            .collect()
    };

    #[cfg(feature = "parallel")]
    let moves: Vec<_> = {
        use rayon::prelude::*;
        index.par_chunks(GROUP).map(solve).collect()
    };
    #[cfg(not(feature = "parallel"))]
    let moves: Vec<_> = index.chunks(GROUP).map(solve).collect();

    for (cell, photo) in moves.into_iter().flatten() {
        order[cell] = photo;
    }
}

fn distance(a: &Point, b: &Point) -> f32 {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum()
}

struct Grid {
    w: usize,
    h: usize,
    at: Vec<usize>,
}

impl Grid {
    fn new(cells: &[Cell]) -> Self {
        let min_x = cells.iter().map(|c| c.x).min().unwrap_or(0);
        let min_y = cells.iter().map(|c| c.y).min().unwrap_or(0);
        let w = cells
            .iter()
            .map(|c| c.x)
            .max()
            .map_or(0, |x| (x - min_x) as usize + 1);
        let h = cells
            .iter()
            .map(|c| c.y)
            .max()
            .map_or(0, |y| (y - min_y) as usize + 1);
        let at = cells
            .iter()
            .map(|c| (c.y - min_y) as usize * w + (c.x - min_x) as usize)
            .collect();
        Self { w, h, at }
    }

    fn longest_side(&self) -> usize {
        self.w.max(self.h)
    }

    /// Mean look around every cell, not counting the sea.
    fn blurred(&self, points: &[Point], order: &[usize], r: usize) -> Vec<Point> {
        let mut map = vec![[0f32; D]; self.w * self.h];
        let mut land = vec![[0f32; 1]; self.w * self.h];
        for (&at, &photo) in self.at.iter().zip(order) {
            map[at] = points[photo];
            land[at] = [1.0];
        }
        let sums = box_sum(&map, self.w, self.h, r);
        let counts = box_sum(&land, self.w, self.h, r);
        self.at
            .iter()
            .map(|&at| sums[at].map(|v| v / counts[at][0]))
            .collect()
    }

    /// Reorders `index` so that consecutive groups are mostly cells from one square.
    fn group_neighbours(&self, index: &mut [usize], rng: &mut Rng) {
        let side = GROUP.isqrt();
        let (dx, dy) = (rng.below(side), rng.below(side));
        index.sort_by_key(|&i| {
            let (x, y) = (self.at[i] % self.w, self.at[i] / self.w);
            ((y + dy) / side, (x + dx) / side)
        });
    }
}
