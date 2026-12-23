//! Bounded apportionment. Allocate a measured floor to each piece, distribute
//! the rest by surface area or face count, and cap every share at full detail.
use super::*;

fn distribute(cap: usize, lower: &[usize], upper: &[usize], weights: &[f64]) -> Vec<usize> {
    let mut out = lower.to_vec();
    let mut remaining = cap - out.iter().sum::<usize>();
    let mut open: Vec<_> = (0..out.len()).filter(|&i| out[i] < upper[i]).collect();
    // Saturate the smallest capacity-to-weight ratios first. The unsaturated
    // pieces then have one common scale factor. No iterative triangle loop.
    open.sort_by(|&i, &j| {
        let cost = |k: usize| (upper[k] - out[k]) as f64 / weights[k];
        cost(i).total_cmp(&cost(j)).then(i.cmp(&j))
    });
    let mut suffix = vec![0.; open.len() + 1];
    for j in (0..open.len()).rev() {
        suffix[j] = suffix[j + 1] + weights[open[j]];
    }
    for (j, &i) in open.iter().enumerate() {
        if remaining == 0 {
            break;
        }
        let space = upper[i] - out[i];
        let total = suffix[j];
        if total == 0. || remaining as f64 * weights[i] >= space as f64 * total {
            let filled = remaining.min(space);
            out[i] += filled;
            remaining -= filled;
            continue;
        }
        let available = remaining;
        let mut fractions = Vec::new();
        for &k in &open[j..] {
            let exact = available as f64 * weights[k] / total;
            let take = (exact.floor() as usize)
                .min(upper[k] - out[k])
                .min(remaining);
            out[k] += take;
            remaining -= take;
            fractions.push((exact - take as f64, k));
        }
        fractions.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, k) in fractions {
            if remaining > 0 && out[k] < upper[k] {
                out[k] += 1;
                remaining -= 1;
            }
        }
        break;
    }
    debug_assert_eq!(remaining, 0);
    out
}

/// The seam-preserving attempt can return more triangles than requested,
/// even at the smallest target. Its measured result is a useful allocation
/// seed, never an assumed minimum or a reason to skip verifying an output.
pub(super) fn proposals(
    source: &Source,
    area: &[f64],
    current: &[usize],
    cap: usize,
) -> Result<Vec<(&'static str, Vec<usize>)>> {
    let limits: Vec<_> = source.pieces.iter().map(|p| p.indices.len() / 3).collect();
    let weights: Vec<_> = limits.iter().map(|&n| n as f64).collect();
    let smallest = vec![1; limits.len()];
    let probes: Vec<usize> = source
        .pieces
        .iter()
        .map(|p| simplify_piece(p, 1, true, true).map(|piece| piece.indices.len() / 3))
        .collect::<Result<_>>()?;
    let mut rows = vec![];
    let mut visited = BTreeSet::new();
    let mut add = |name, plan: Vec<usize>| {
        if visited.insert(plan.clone()) {
            rows.push((name, plan))
        }
    };
    let start = current.iter().sum::<usize>().min(cap);
    let base = probes.iter().sum::<usize>();
    let retained: Vec<_> = probes
        .iter()
        .zip(current)
        .zip(&limits)
        .map(|((&floor, &old), &fine)| floor.max(old).min(fine))
        .collect();
    if current.iter().sum::<usize>() <= cap && current.iter().zip(&limits).all(|(a, b)| a <= b) {
        add("current", current.to_vec());
    }
    if base <= cap {
        add("probe", probes.clone());
    }
    if retained.iter().sum::<usize>() <= cap {
        add("retain", retained);
    }
    // Invert the importer's round(total * section / detail). This is the
    // first scalar target that would cover all observed section probes
    // under proportional allocation. Test it explicitly: returned face
    // counts, chart distortion and stream bytes need not be monotonic.
    let aligned = probes
        .iter()
        .zip(&limits)
        .filter(|(p, _)| **p > 1)
        .map(|(&p, &n)| {
            ((2 * p as u64 - 1) * source.triangles as u64).div_ceil(2 * n as u64) as usize
        })
        .max()
        .unwrap_or(1)
        .clamp(limits.len(), cap);
    for budget in [start, aligned, cap] {
        let lower = if base <= budget { &probes } else { &smallest };
        add("area", distribute(budget, lower, &limits, area));
        add("faces", distribute(budget, lower, &limits, &weights));
        add(
            "proportional",
            distribute(budget, &smallest, &limits, &weights),
        );
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn weighted_shares_keep_flat_pieces_and_clamp_at_source() {
        assert_eq!(
            distribute(100, &[20, 1], &[700, 8], &[45., 55.]),
            vec![92, 8]
        );
        assert_eq!(
            distribute(10, &[1, 1, 1], &[9, 9, 9], &[1., 1., 1.]),
            vec![4, 3, 3]
        );
        assert_eq!(
            distribute(4, &[1, 1, 1], &[2, 2, 2], &[0., 0., 0.]),
            vec![2, 1, 1]
        );
        for cap in 6..=805 {
            for weights in [[0., 1., 2.], [1e-30, 1e20, 3.], [1., 1., 1.], [1., 0., 0.]] {
                let shares = distribute(cap, &[1, 2, 3], &[2, 3, 800], &weights);
                assert_eq!(shares.iter().sum::<usize>(), cap);
                assert!(
                    (1..=2).contains(&shares[0])
                        && (2..=3).contains(&shares[1])
                        && (3..=800).contains(&shares[2])
                );
            }
        }
    }
}
