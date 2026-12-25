//! Where each copy of a pattern goes.
use super::{euler, rotation};
use crate::kernel::{
    doc::{Layout, Point3},
    fault::{Fault, Result},
};
use glam::{DAffine3, DMat3, DVec3};

/// One pattern makes at most this many copies.
pub const MAX_COPIES: u64 = 10_000;

/// Transforms for every copy, the original first. A ring that spans a full
/// turn spaces its copies evenly. A shorter one puts the last copy at `angle`.
/// A centred grid moves the original too, so that its middle stays put.
pub fn copies(layout: &Layout) -> Result<Vec<DAffine3>> {
    match layout {
        Layout::Line { count, step } => {
            check(&[*count])?;
            let step = stride(*step, &[*count; 3], true)?;
            Ok((0..*count).map(|i| DAffine3::from_translation(step * f64::from(i))).collect())
        }
        Layout::Ring { count, axis, center, angle } => {
            check(&[*count])?;
            if !angle.is_finite() || angle.abs() > 360. || (*count > 1 && angle.abs() < 1e-9) {
                return Err(Fault::new("copy_angle", format!("A ring spans up to 360 degrees either way, not {angle}."))
                    .fix("angle: 360"));
            }
            let gaps = if angle.abs() == 360. { *count } else { (*count - 1).max(1) };
            let center = finite(*center)?;
            Ok((0..*count)
                .map(|i| {
                    let turn = rotation(axis.vector(), angle * f64::from(i) / f64::from(gaps));
                    DAffine3::from_mat3_translation(turn, center - turn * center)
                })
                .collect())
        }
        Layout::Grid { counts, step, centered } => {
            check(counts)?;
            let step = stride(*step, counts, false)?;
            let last = DVec3::from_array(counts.map(|n| f64::from(n - 1)));
            let start = if *centered { last * -0.5 } else { DVec3::ZERO };
            let mut out = vec![];
            for y in 0..counts[1] {
                for z in 0..counts[2] {
                    for x in 0..counts[0] {
                        let at = DVec3::new(f64::from(x), f64::from(y), f64::from(z)) + start;
                        out.push(DAffine3::from_translation(at * step));
                    }
                }
            }
            Ok(out)
        }
        Layout::Places { places } => {
            check(&[places.len() as u32])?;
            places
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let (at, turn, size) = (finite(p.move_by)?, finite(p.rotate)?, finite(p.scale)?);
                    if size.abs().min_element() < 1e-6 {
                        return Err(Fault::new("flat_scale", format!("The scale of copy {} would flatten it. Every number must differ from 0.", i + 1)).fix("scale: 1"));
                    }
                    Ok(DAffine3::from_mat3_translation(euler(turn.to_array()) * DMat3::from_diagonal(size), at))
                })
                .collect()
        }
    }
}
fn check(counts: &[u32]) -> Result<()> {
    let total: u64 = counts.iter().map(|&n| u64::from(n)).fold(1, u64::saturating_mul);
    if (1..=MAX_COPIES).contains(&total) {
        return Ok(());
    }
    Err(Fault::new("copy_count", format!("A pattern makes 1 to {MAX_COPIES} copies including the original, not {total}."))
        .fix(if total == 0 { "Use 1 along a direction that does not repeat." } else { "Use fewer copies, or put detail in the texture." }))
}
fn finite(p: Point3) -> Result<DVec3> {
    let p = DVec3::from_array(p);
    if p.is_finite() { Ok(p) } else { Err(Fault::new("copy_step", "A pattern's step and center must be finite numbers.")) }
}
fn stride(step: Point3, counts: &[u32; 3], line: bool) -> Result<DVec3> {
    let p = finite(step)?;
    let still = if line {
        counts[0] > 1 && p.length_squared() < 1e-18
    } else {
        (0..3).any(|i| counts[i] > 1 && step[i].abs() < 1e-9)
    };
    if still {
        return Err(Fault::new("copy_step", format!("The step {step:?} would put copies on top of each other."))
            .fix("Give a step for every direction that repeats, such as `[0.2, 0, 0]`."));
    }
    Ok(p)
}
