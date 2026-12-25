use std::f64::consts::TAU;

use crate::rng::Rng;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Cell {
    pub x: i32,
    pub y: i32,
}

/// `n` cells around the origin, from the centre outwards, with an uneven coastline.
///
/// With the same seed a smaller island is always a prefix of a bigger one, so an island can
/// grow without moving the cells it already has.
pub fn island(n: usize, seed: u64) -> Vec<Cell> {
    let mut rng = Rng::new(seed);
    let waves: [(f64, f64, f64); 5] =
        std::array::from_fn(|i| (i as f64 + 2.0, rng.unit() * TAU, 0.16 / (i as f64 + 1.4)));
    let distance = |cell: &Cell| {
        let (x, y) = (cell.x as f64, cell.y as f64 * 1.25);
        let angle = y.atan2(x);
        let reach: f64 = waves
            .iter()
            .map(|(f, phase, amp)| amp * (f * angle + phase).sin())
            .sum();
        x.hypot(y) / (1.0 + reach)
    };

    let half = (n as f64).sqrt() as i32 + 3;
    let mut cells: Vec<(f64, Cell)> = (-half..=half)
        .flat_map(|y| (-half..=half).map(move |x| Cell { x, y }))
        .map(|cell| (distance(&cell), cell))
        .collect();
    cells.sort_by(|(a, p), (b, q)| a.total_cmp(b).then((p.y, p.x).cmp(&(q.y, q.x))));
    cells.into_iter().take(n).map(|(_, cell)| cell).collect()
}
