use std::collections::VecDeque;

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
/// Blur radius for fitting new photos into an existing map.
const EXTEND_RADIUS: f32 = 3.0;
/// Old photos may move this many cells for free, further moves cost more and more.
const FREE_MOVE: f32 = 1.5;
const MOVE_COST: f32 = 0.02;
/// The blurred map is refreshed after this many new photos.
const INSERT_BATCH: usize = 16;

#[derive(Clone, Copy, Debug)]
pub struct Options {
    /// 0 ignores time, 1 makes it dominate colour.
    pub time_weight: f32,
    pub seed: u64,
}

impl Default for Options {
    fn default() -> Self {
        Self { time_weight: 0.4, seed: 1 }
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
    assert_eq!(cells.len(), photos.len(), "every photo needs exactly one cell");
    let mut rng = Rng::new(options.seed);
    let mut order: Vec<usize> = (0..photos.len()).collect();
    rng.shuffle(&mut order);
    let grid = Grid::new(cells);
    let radius = grid.longest_side() as f32 / 2.0;
    let homes = vec![None; photos.len()];
    sort(&points(photos, options.time_weight), &grid, &mut order, radius, &homes, rng, progress);
    order
}

/// Adds the photos missing from `order` to a map that grew by the last `cells`. Photos that are
/// already on the map stay within a few cells of their places.
pub fn extend(photos: &[Photo], cells: &[Cell], order: &[usize], options: Options) -> Vec<usize> {
    assert_eq!(cells.len(), photos.len(), "every photo needs exactly one cell");
    let grid = Grid::new(cells);
    let points = points(photos, options.time_weight);
    let mut homes = vec![None; photos.len()];
    for (cell, &photo) in order.iter().enumerate() {
        homes[photo] = Some(grid.position(cell));
    }
    let new: Vec<usize> = (0..photos.len()).filter(|&photo| homes[photo].is_none()).collect();
    assert_eq!(order.len() + new.len(), photos.len(), "a photo is placed twice");

    let mut placed: Vec<Option<usize>> = order.iter().copied().map(Some).collect();
    placed.resize(cells.len(), None);
    for batch in new.chunks(INSERT_BATCH) {
        let targets = grid.blurred(&points, &placed, EXTEND_RADIUS as usize);
        for &photo in batch {
            insert(&grid, &points, &targets, &mut placed, photo);
        }
    }
    let mut order: Vec<usize> = placed.into_iter().flatten().collect();
    sort(&points, &grid, &mut order, EXTEND_RADIUS, &homes, Rng::new(options.seed), |_, _| {});
    order
}

/// Puts a photo where it fits best and shifts the photos between that cell and the nearest empty
/// one by a single step.
fn insert(grid: &Grid, points: &[Point], targets: &[Point], placed: &mut [Option<usize>], photo: usize) {
    let best = (0..placed.len()).filter(|&cell| placed[cell].is_some()).min_by(|&a, &b| {
        distance(&points[photo], &targets[a]).total_cmp(&distance(&points[photo], &targets[b]))
    });
    let Some(best) = best else {
        placed[0] = Some(photo);
        return;
    };
    let mut path = grid.path_to(best, |cell| placed[cell].is_none());
    while let (Some(empty), Some(&next)) = (path.pop(), path.last()) {
        placed[empty] = placed[next];
    }
    placed[best] = Some(photo);
}

fn sort(
    points: &[Point],
    grid: &Grid,
    order: &mut [usize],
    mut radius: f32,
    homes: &[Option<(i32, i32)>],
    mut rng: Rng,
    mut progress: impl FnMut(&[usize], f32),
) {
    if order.len() < 2 {
        return;
    }
    let anchored = homes.iter().any(Option::is_some);
    let mut index: Vec<usize> = (0..order.len()).collect();
    let steps = ((1.0 / radius.max(1.0)).ln() / COOLING.ln()).ceil() as usize + 1;
    for step in 0..steps {
        let placed: Vec<_> = order.iter().copied().map(Some).collect();
        let targets = grid.blurred(points, &placed, radius.max(1.0) as usize);
        for pass in 0..PASSES {
            rng.shuffle(&mut index);
            if anchored || (radius <= GLOBAL_RADIUS && pass % 2 == 0) {
                grid.group_neighbours(&mut index, &mut rng);
            }
            reassign(order, &index, |photo, cell| {
                let moved = homes[photo].map_or(0.0, |home| {
                    let (x, y) = grid.position(cell);
                    let cells = ((x - home.0) as f32).hypot((y - home.1) as f32);
                    MOVE_COST * (cells - FREE_MOVE).max(0.0).powi(2)
                });
                distance(&points[photo], &targets[cell]) + moved
            });
        }
        radius *= COOLING;
        progress(order, (step + 1) as f32 / steps as f32);
    }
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

fn reassign(order: &mut [usize], index: &[usize], price: impl Fn(usize, usize) -> f32 + Sync) {
    let solve = |group: &[usize]| -> Vec<(usize, usize)> {
        let n = group.len();
        let mut cost = Vec::with_capacity(n * n);
        for &from in group {
            cost.extend(group.iter().map(|&to| price(order[from], to)));
        }
        let rows = assign(&cost, n);
        rows.into_iter().enumerate().map(|(col, row)| (group[col], order[group[row]])).collect()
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
    cell_of: Vec<Option<usize>>,
}

impl Grid {
    fn new(cells: &[Cell]) -> Self {
        let min_x = cells.iter().map(|c| c.x).min().unwrap_or(0);
        let min_y = cells.iter().map(|c| c.y).min().unwrap_or(0);
        let w = cells.iter().map(|c| c.x).max().map_or(0, |x| (x - min_x) as usize + 1);
        let h = cells.iter().map(|c| c.y).max().map_or(0, |y| (y - min_y) as usize + 1);
        let at: Vec<usize> =
            cells.iter().map(|c| (c.y - min_y) as usize * w + (c.x - min_x) as usize).collect();
        let mut cell_of = vec![None; w * h];
        for (cell, &at) in at.iter().enumerate() {
            cell_of[at] = Some(cell);
        }
        Self { w, h, at, cell_of }
    }

    fn longest_side(&self) -> usize {
        self.w.max(self.h)
    }

    fn position(&self, cell: usize) -> (i32, i32) {
        ((self.at[cell] % self.w) as i32, (self.at[cell] / self.w) as i32)
    }

    /// Shortest way over land from a cell to the nearest one that is a `goal`, both included.
    fn path_to(&self, from: usize, goal: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut came_from = vec![usize::MAX; self.at.len()];
        came_from[from] = from;
        let mut queue = VecDeque::from([from]);
        while let Some(cell) = queue.pop_front() {
            if goal(cell) {
                let mut path = vec![cell];
                while path[path.len() - 1] != from {
                    path.push(came_from[path[path.len() - 1]]);
                }
                path.reverse();
                return path;
            }
            let (x, y) = self.position(cell);
            for (dx, dy) in [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (-1, -1), (1, -1)] {
                if let Some(next) = self.cell_at(x + dx, y + dy)
                    && came_from[next] == usize::MAX
                {
                    came_from[next] = cell;
                    queue.push_back(next);
                }
            }
        }
        unreachable!("the island is connected and has an empty cell")
    }

    fn cell_at(&self, x: i32, y: i32) -> Option<usize> {
        let inside = (0..self.w as i32).contains(&x) && (0..self.h as i32).contains(&y);
        inside.then(|| self.cell_of[y as usize * self.w + x as usize]).flatten()
    }

    /// Mean look around every cell, not counting the sea and empty cells.
    fn blurred(&self, points: &[Point], placed: &[Option<usize>], r: usize) -> Vec<Point> {
        let mut map = vec![[0f32; D]; self.w * self.h];
        let mut land = vec![[0f32; 1]; self.w * self.h];
        for (&at, photo) in self.at.iter().zip(placed) {
            if let Some(photo) = *photo {
                map[at] = points[photo];
                land[at] = [1.0];
            }
        }
        let sums = box_sum(&map, self.w, self.h, r);
        let counts = box_sum(&land, self.w, self.h, r);
        self.at.iter().map(|&at| sums[at].map(|v| v / counts[at][0].max(1.0))).collect()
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
