//! Detached floating `ocean.Piece` bodies (up to 40 dynamic bodies).
//! Receives incident waves and wakes without taking a vessel wake slot.

use crate::compound;
use crate::geometry;
use crate::hydro::{
    BodyView, DiagSink, Hull, HullEntry, MIN_AREA, N, PieceEntry, StepFrame, V, Wrench, solve_body,
};
use crate::schema::{MAX_PIECES, PieceComponent, PieceDiagnostics, PiecePartsComponent};
use crate::trail::DipoleSet;
use crate::waves::{Sample, sqrt_f32};
use std::collections::BTreeMap;
use world::{BodyKind, Physics, Shape};

pub const COLUMN: u32 = 8;
pub const UNSUPPORTED: u32 = 9;
pub const INVALID: u32 = 10;

pub(crate) fn read_piece(cfg: &PieceComponent) -> Hull {
    Hull {
        custom: false,
        columns: [[0.0; 4]; N],
        heights: [0.0; N],
        area: 0.0,
        density: cfg.density,
        drag: cfg.drag,
        lift: [0.0; 2],
        damping: cfg.damping,
        friction: cfg.friction,
        spin: cfg.spin,
        ballast: 0.0,
        wake: 0.0,
    }
}

pub(crate) fn piece_shape_mode(
    b: &BodyView<'_>,
    cfg: &PieceComponent,
    bounds: &mut geometry::Bounds,
) -> Option<u32> {
    if b.kind != BodyKind::Dynamic {
        return Some(UNSUPPORTED);
    }
    if cfg.model == 0 {
        return if matches!(b.shape, Shape::Convex { .. }) {
            None
        } else {
            Some(UNSUPPORTED)
        };
    }
    prepare(cfg.column, cfg.half_extents, bounds)
}

pub(crate) fn prepare(
    [x, y, z, volume]: [f32; 4],
    half: V,
    bounds: &mut geometry::Bounds,
) -> Option<u32> {
    let [a, d, c] = half;
    if x.abs() > 1000.0
        || y.abs() > 1000.0
        || z.abs() > 1000.0
        || half.iter().any(|&r| r < 1e-5)
        || volume < 1e-8
        || volume > 8.001 * a * d * c
        || volume < (2.0 * MIN_AREA) * d
    {
        return Some(INVALID);
    }
    let k = sqrt_f32(volume / (8.0 * a * d * c));
    bounds[0] = [x, y, z];
    bounds[1] = [a * k, d, c * k];
    Some(COLUMN)
}

fn clear(diag: &mut PieceDiagnostics, status: u32) {
    *diag = PieceDiagnostics {
        geometry: status,
        ..Default::default()
    };
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn solve_pieces(
    frame: &StepFrame,
    physics: &Physics,
    hulls: &BTreeMap<String, HullEntry>,
    pieces: &mut BTreeMap<String, PieceEntry>,
    piece_parts: &BTreeMap<String, PiecePartsComponent>,
    wrenches: &mut Vec<(String, Wrench)>,
    receiving: &mut impl FnMut(u64, V, [f32; 2]) -> DipoleSet,
    sample: &mut impl FnMut(&DipoleSet, V) -> Sample,
) -> Result<(), String> {
    if pieces.len() > MAX_PIECES {
        return Err(format!("ocean supports at most {MAX_PIECES} Piece entities"));
    }
    for (id, entry) in pieces.iter_mut() {
        if hulls.contains_key(id) {
            return Err(format!("entity {id} cannot have both ocean.Hull and ocean.Piece"));
        }
        let Some(mut b) = BodyView::from_physics(id, physics) else {
            clear(&mut entry.diag, UNSUPPORTED);
            continue;
        };
        if !b.enabled {
            clear(&mut entry.diag, 0);
            continue;
        }
        if matches!(b.shape, Shape::Compound { .. }) {
            if b.kind != BodyKind::Dynamic {
                clear(&mut entry.diag, UNSUPPORTED);
            } else {
                match compound::solve(
                    &mut b,
                    &entry.config,
                    piece_parts.get(id),
                    &mut entry.diag,
                    frame,
                    receiving,
                    sample,
                ) {
                    Ok(Some(w)) => wrenches.push((id.clone(), w)),
                    Ok(None) => {}
                    Err(status) => clear(&mut entry.diag, status),
                }
            }
            continue;
        }
        let mut bounds = geometry::Bounds::default();
        let mode = piece_shape_mode(&b, &entry.config, &mut bounds);
        let h = read_piece(&entry.config);
        let mut sink = DiagSink::Piece(&mut entry.diag);
        let (_, wrench) = solve_body(
            &mut b,
            false,
            h,
            mode,
            &mut bounds,
            frame,
            &mut sink,
            receiving,
            sample,
        );
        if let Some(w) = wrench {
            wrenches.push((id.clone(), w));
        }
    }
    Ok(())
}
