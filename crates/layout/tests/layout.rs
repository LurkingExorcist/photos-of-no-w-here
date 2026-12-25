use std::collections::HashSet;

use layout::{Cell, Options, Photo, arrange, describe, extend, island};

fn photo(rgb: [u8; 3], taken_at: i64) -> Photo {
    let rgba: Vec<u8> = (0..64)
        .flat_map(|_| [rgb[0], rgb[1], rgb[2], 255])
        .collect();
    Photo {
        look: describe(&rgba, 8),
        taken_at,
    }
}

/// Colours from a low-discrepancy sequence with dates unrelated to them.
fn photos(n: usize) -> Vec<Photo> {
    let part = |i: usize, step: f64| ((i as f64 * step).fract() * 255.0) as u8;
    (0..n)
        .map(|i| {
            let rgb = [
                part(i, 0.819_172_5),
                part(i, 0.671_043_6),
                part(i, 0.549_700_5),
            ];
            photo(rgb, (i * 7919 % n) as i64 * 86_400)
        })
        .collect()
}

fn colour_gap(photos: &[Photo], cells: &[Cell], order: &[usize]) -> f32 {
    neighbours(cells)
        .map(|(a, b)| {
            let (a, b) = (&photos[order[a]].look, &photos[order[b]].look);
            (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
        })
        .sum::<f32>()
        / neighbours(cells).count() as f32
}

fn time_gap(photos: &[Photo], cells: &[Cell], order: &[usize]) -> f64 {
    let days = |i: usize| photos[order[i]].taken_at / 86_400;
    neighbours(cells)
        .map(|(a, b)| days(a).abs_diff(days(b)) as f64)
        .sum::<f64>()
        / neighbours(cells).count() as f64
}

fn neighbours(cells: &[Cell]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let at: std::collections::HashMap<_, _> =
        cells.iter().enumerate().map(|(i, c)| (*c, i)).collect();
    cells.iter().enumerate().flat_map(move |(i, c)| {
        [Cell { x: c.x + 1, y: c.y }, Cell { x: c.x, y: c.y + 1 }]
            .iter()
            .filter_map(|next| at.get(next).map(|&j| (i, j)))
            .collect::<Vec<_>>()
    })
}

fn is_permutation(order: &[usize]) -> bool {
    order.iter().collect::<HashSet<_>>().len() == order.len()
}

#[test]
fn every_photo_is_used_once_and_neighbours_match() {
    let photos = photos(600);
    let cells = island(photos.len(), 3);
    let shuffled: Vec<usize> = (0..photos.len()).collect();
    let order = arrange(
        &photos,
        &cells,
        Options {
            time_weight: 0.0,
            seed: 1,
        },
        |_, _| {},
    );
    assert!(is_permutation(&order));
    let (before, after) = (
        colour_gap(&photos, &cells, &shuffled),
        colour_gap(&photos, &cells, &order),
    );
    assert!(after < before / 4.0, "{before} -> {after}");
}

#[test]
fn time_weight_brings_dates_together() {
    let photos = photos(600);
    let cells = island(photos.len(), 3);
    let gap = |time_weight| {
        let order = arrange(
            &photos,
            &cells,
            Options {
                time_weight,
                seed: 1,
            },
            |_, _| {},
        );
        time_gap(&photos, &cells, &order)
    };
    let (without, with) = (gap(0.0), gap(0.8));
    assert!(with < without / 2.0, "{without} -> {with}");
}

#[test]
fn same_seed_gives_same_map() {
    let photos = photos(200);
    let cells = island(photos.len(), 3);
    let run = || arrange(&photos, &cells, Options::default(), |_, _| {});
    assert_eq!(run(), run());
}

#[test]
fn island_is_connected_and_grows_in_place() {
    for n in [1, 2, 10, 500, 2700] {
        let cells = island(n, 3);
        let all: HashSet<_> = cells.iter().copied().collect();
        assert_eq!(all.len(), n);
        let mut seen = HashSet::from([cells[0]]);
        let mut queue = vec![cells[0]];
        while let Some(c) = queue.pop() {
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                let next = Cell {
                    x: c.x + dx,
                    y: c.y + dy,
                };
                if all.contains(&next) && seen.insert(next) {
                    queue.push(next);
                }
            }
        }
        assert_eq!(seen.len(), n, "island of {n} is broken apart");
        assert_eq!(island(n + 100, 3)[..n], cells);
    }
}

#[test]
fn new_photos_do_not_shuffle_the_map() {
    let all = photos(660);
    let old = arrange(&all[..600], &island(600, 3), Options::default(), |_, _| {});
    let cells = island(all.len(), 3);
    let order = extend(&all, &cells, &old, Options::default());
    assert!(is_permutation(&order) && order.len() == all.len());

    let mut was = vec![0; 600];
    old.iter()
        .enumerate()
        .for_each(|(cell, &photo)| was[photo] = cell);
    let mut moves: Vec<i32> = order
        .iter()
        .enumerate()
        .filter(|&(_, &photo)| photo < 600)
        .map(|(cell, &photo)| {
            let (a, b) = (cells[was[photo]], cells[cell]);
            (a.x - b.x).abs().max((a.y - b.y).abs())
        })
        .collect();
    moves.sort_unstable();
    println!(
        "moved: median {}, p90 {}, max {}",
        moves[300], moves[540], moves[599]
    );
    assert!(moves[300] <= 3, "median photo moved {} cells", moves[300]);
}

#[test]
fn handles_tiny_maps() {
    for n in 0..4 {
        let photos = photos(n);
        assert_eq!(
            arrange(&photos, &island(n, 1), Options::default(), |_, _| {}).len(),
            n
        );
    }
}
