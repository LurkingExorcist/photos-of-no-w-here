/// Solves the assignment problem for an `n * n` row-major cost matrix with shortest augmenting
/// paths. Returns the row given to each column.
pub fn assign(cost: &[f32], n: usize) -> Vec<usize> {
    let mut row_potential = vec![0f32; n + 1];
    let mut col_potential = vec![0f32; n + 1];
    let mut row_of = vec![0usize; n + 1];
    let mut previous = vec![0usize; n + 1];
    let mut slack = vec![0f32; n + 1];
    let mut used = vec![false; n + 1];

    for row in 1..=n {
        row_of[0] = row;
        slack.fill(f32::INFINITY);
        used.fill(false);
        let mut col = 0;
        while row_of[col] != 0 {
            used[col] = true;
            let current = row_of[col];
            let costs = &cost[(current - 1) * n..current * n];
            let potential = row_potential[current];
            let (mut delta, mut next) = (f32::INFINITY, 0);
            for j in 1..=n {
                if used[j] {
                    continue;
                }
                let reduced = costs[j - 1] - potential - col_potential[j];
                if reduced < slack[j] {
                    slack[j] = reduced;
                    previous[j] = col;
                }
                if slack[j] < delta {
                    delta = slack[j];
                    next = j;
                }
            }
            for j in 0..=n {
                if used[j] {
                    row_potential[row_of[j]] += delta;
                    col_potential[j] -= delta;
                } else {
                    slack[j] -= delta;
                }
            }
            col = next;
        }
        while col != 0 {
            row_of[col] = row_of[previous[col]];
            col = previous[col];
        }
    }
    row_of[1..].iter().map(|row| row - 1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rng::Rng;

    fn cheapest(cost: &[f32], n: usize, row: usize, taken: &mut Vec<bool>) -> f32 {
        if row == n {
            return 0.0;
        }
        let mut best = f32::INFINITY;
        for col in 0..n {
            if !taken[col] {
                taken[col] = true;
                best = best.min(cost[row * n + col] + cheapest(cost, n, row + 1, taken));
                taken[col] = false;
            }
        }
        best
    }

    #[test]
    fn matches_brute_force() {
        let mut rng = Rng::new(7);
        for n in 1..=7 {
            for _ in 0..20 {
                let cost: Vec<f32> = (0..n * n).map(|_| rng.unit() as f32).collect();
                let rows = assign(&cost, n);
                let mut sorted = rows.clone();
                sorted.sort_unstable();
                assert_eq!(sorted, (0..n).collect::<Vec<_>>());
                let total: f32 = rows
                    .iter()
                    .enumerate()
                    .map(|(col, row)| cost[row * n + col])
                    .sum();
                assert!((total - cheapest(&cost, n, 0, &mut vec![false; n])).abs() < 1e-4);
            }
        }
    }
}
