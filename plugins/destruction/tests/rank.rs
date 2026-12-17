#[path = "../src/rank.rs"]
mod rank;
#[test]
fn selection() {
    let mut rng = 55u32;
    let mut roll = || {
        rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
        rng
    };
    for run in 0..24_000 {
        let n = run % 65;
        let mut rows = Vec::new();
        for i in 0..n {
            if run % 3 == 0 && roll() % 5 == 0 {
                continue;
            }
            let priority = run % 5 != 0 && roll() % 2 != 0;
            let impulse = match run % 6 {
                0 => 0.,
                1 => -0.,
                2 => i as f32,
                3 => (64 - i) as f32,
                4 => (roll() % 4) as f32,
                _ => f32::from_bits(roll() % 0x7f800000),
            };
            rows.push((i, priority, impulse));
        }
        let (mask, dropped) = rank::strongest(rows.iter().copied());
        rows.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| b.2.partial_cmp(&a.2).unwrap())
                .then(a.0.cmp(&b.0))
        });
        assert_eq!(dropped, rows.len().saturating_sub(16) as u32);
        assert_eq!(
            mask,
            rows.iter().take(16).fold(0u64, |m, x| m | 1u64 << x.0)
        );
    }
}
