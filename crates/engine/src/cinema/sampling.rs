//! Camera sampling and replay identity are independent controls. Do not
//! put settings, crop bounds, tile order or build IDs in the rotation key.
use super::*;

pub(super) fn parse(args: &Value) -> Result<Option<u32>> {
    args.get("samplingSeed")
        .map(|v| {
            v.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .context("samplingSeed must be an integer in 0..=4294967295")
        })
        .transpose()
}

pub(super) fn source(seed: Option<u32>) -> Value {
    json!({"version":1,"mode":if seed.is_some(){"explicit"}else{"take"},
           "samplingSeed":seed,"shiftBases":[2,3],"pupilBases":[5,7]})
}

pub(super) fn frame_seed(
    requested: Option<u32>,
    take: &str,
    shot: &str,
    frame: u32,
) -> Result<u32> {
    let digest = match requested {
        Some(n) => world::fingerprint(&("film.sampling.v1", n, shot, frame)),
        // This exact tuple is the rotation key of historical plans.
        None => world::fingerprint(&(take, shot, frame)),
    };
    Ok(u32::from_str_radix(&digest[..8], 16)?)
}

/// Keep the user input and the resolved rotations inside the signed sample.
/// Omit both on old plans so that a resume can reuse every prior receipt.
pub(super) fn stamp(plan: &Plan, frame: u32, sample: &mut Value) -> Result<()> {
    if let Some(n) = plan.settings.sampling_seed {
        let mut views = Vec::new();
        for (shot, _) in plan.sequence.views(frame) {
            let seed = frame_seed(Some(n), &plan.recording.integrity, &shot.id, frame)?;
            views.push(json!({"shot":shot.id,"seed":seed}));
        }
        sample["samplingSeed"] = json!(n);
        sample["sampling"] = source(Some(n));
        sample["sampling"]["views"] = Value::Array(views);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotations_are_stable_and_domain_separated() -> Result<()> {
        let seed = |n| frame_seed(n, "takeA", "left", 19);
        let history = world::fingerprint(&("takeA", "left", 19u32));
        assert_eq!(seed(None)?, u32::from_str_radix(&history[..8], 16)?);
        assert_ne!(seed(None)?, frame_seed(None, "takeB", "left", 19)?);
        for n in [Some(0), Some(u32::MAX)] {
            assert_eq!(seed(n)?, frame_seed(n, "takeB", "left", 19)?);
            assert_ne!(seed(n)?, frame_seed(n, "takeA", "right", 19)?);
            assert_ne!(seed(n)?, frame_seed(n, "takeA", "left", 20)?);
            assert_ne!(seed(n)?, seed(None)?);
        }
        assert_ne!(seed(Some(0))?, seed(Some(u32::MAX))?);
        Ok(())
    }

    #[test]
    fn seed_contract() -> Result<()> {
        assert_eq!(parse(&json!({}))?, None);
        for n in [0, u32::MAX] {
            assert_eq!(parse(&json!({"samplingSeed":n}))?, Some(n));
        }
        for value in [
            json!(null),
            json!(-1),
            json!(0.25),
            json!("0"),
            json!(4294967296u64),
        ] {
            assert!(parse(&json!({"samplingSeed":value})).is_err());
        }
        Ok(())
    }
}
