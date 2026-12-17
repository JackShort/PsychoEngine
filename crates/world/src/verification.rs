//! Cross-target verification fixtures. The shipping player has no alternate rules mode.
use crate::*;
use std::collections::BTreeMap;

/// Independent native oracle for the bundled orders.psy contract.
pub struct Reference;
impl OrderPolicy for Reference {
    fn decide(&mut self, batch: &[Intent]) -> Result<Vec<Verdict>> {
        Ok(batch
            .iter()
            .map(|v| {
                let result = match v {
                    v if v.owner != v.seat => "foreign",
                    v if !v.active => "inactive",
                    v if !v.valid_goal => "invalid_goal",
                    v if v.append && v.queue_size >= 8 => "queue_full",
                    v if v.action == "rally" && v.cooldown > 0 => "cooldown",
                    _ => "accept",
                };
                Verdict {
                    id: v.id,
                    result: result.into(),
                }
            })
            .collect())
    }
}
/// Gather at least 1,000 decisions per clock interval. A single hosted call
/// can easily be shorter than the browser's clock resolution.
pub fn repetitions(count: usize) -> usize {
    1_000usize.div_ceil(count.max(1))
}
/// Time the rule boundary, including marshalling and returned verdicts. All
/// fixture setup and independent reference comparisons are outside the clock.
/// Return the cost of one workload in milliseconds, averaged within a sample.
pub fn exercise<P: OrderPolicy>(
    policy: &mut P,
    count: usize,
    batched: bool,
    now: impl Fn() -> f64,
) -> Result<f64> {
    if count == 0 || count > MAX_SOLDIERS {
        return Err("invalid benchmark size".into());
    }
    let components = BTreeMap::new();
    let intents: Vec<_> = (0..count)
        .map(|i| Intent {
            id: i,
            tick: 42,
            formation: "oak_watch",
            action: if i % 3 == 0 { "rally" } else { "advance" },
            seat: 0,
            owner: (i % 19 == 8) as u8,
            active: i % 11 != 3,
            valid_goal: i % 37 != 22,
            cooldown: (i % 5) as u32,
            queue_size: i % 10,
            append: i % 2 == 1,
            morale: 93,
            components: &components,
        })
        .collect();
    let expected = Reference.decide(&intents)?;
    let repeats = repetitions(count);
    let mut result = Vec::with_capacity(count * repeats);
    let start = now();
    for _ in 0..repeats {
        if batched {
            result.extend(policy.decide(&intents)?);
        } else {
            for input in &intents {
                result.extend(policy.decide(std::slice::from_ref(input))?)
            }
        }
    }
    let elapsed = (now() - start) / repeats as f64;
    let oracle = expected.iter().cycle().take(count * repeats);
    if result
        .iter()
        .map(|r| (r.id, &r.result))
        .ne(oracle.map(|r| (r.id, &r.result)))
    {
        return Err("benchmark contract differs from reference".into());
    }
    std::hint::black_box(result);
    Ok(elapsed)
}
