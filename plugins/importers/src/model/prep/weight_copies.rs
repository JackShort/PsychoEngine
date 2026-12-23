//! Optional identical influences on selected authored vertex records. All
//! addresses are checked before fitting. The solver's welded positions stay
//! immutable even when another UV seam has the same position.
use super::*;

const MAX_GROUPS: usize = 8_192;
const MAX_DESTINATIONS: usize = 65_536;

pub(crate) fn schema() -> Value {
    let index = json!({"type":"integer","minimum":0});
    json!({"type":"array","minItems":1,"maxItems":MAX_GROUPS,
        "description":format!("Generated rigs on directly indexed inline meshes. Use rig.zones piece order and original local mesh.positions indices. Copy final normalized influences after smoothing. At most {MAX_DESTINATIONS} destinations in total. Each destination has one writer and cannot be a source. Omit topology and UV remapping."),
        "items":{"type":"object","additionalProperties":false,"required":["piece","from","to"],
            "properties":{"piece":index,"from":index,
                "to":{"type":"array","uniqueItems":true,"minItems":1,"maxItems":MAX_DESTINATIONS,"items":index}}}})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Group {
    piece: usize,
    from: usize,
    to: Vec<usize>,
}

pub(super) fn validate(source: &Source, groups: &[Group]) -> Result<()> {
    ensure!(
        (1..=MAX_GROUPS).contains(&groups.len()),
        "rig.weightCopies needs 1..{MAX_GROUPS} groups"
    );
    let original = source.inline_indices.as_ref().context(
        "rig.weightCopies requires directly authored indexed mesh geometry with a generated rig",
    )?;
    ensure!(
        source.rig.skins.is_empty(),
        "rig.weightCopies cannot address an existing skin"
    );
    let mut writers = BTreeSet::new();
    for (i, group) in groups.iter().enumerate() {
        let piece = group.piece;
        let part = source
            .pieces
            .get(piece)
            .with_context(|| format!("rig.weightCopies[{i}] has no piece {piece}"))?;
        let size = part.vertices.len();
        ensure!(
            original.get(&piece) == Some(&size)
                && part.skin.is_none()
                && part.node.is_none()
                && part.targets.is_empty(),
            "rig.weightCopies[{i}] piece {piece} must preserve original mesh.positions and explicit mesh.indices"
        );
        ensure!(
            group.from < size && !group.to.is_empty(),
            "rig.weightCopies[{i}] requires a valid from index and nonempty to array"
        );
        ensure!(
            group.to.len() <= MAX_DESTINATIONS - writers.len(),
            "rig.weightCopies supports at most {MAX_DESTINATIONS} destinations in total"
        );
        for &index in &group.to {
            ensure!(
                index < size && index != group.from,
                "rig.weightCopies[{i}] invalid or self destination {index} in piece {piece}"
            );
            ensure!(
                writers.insert((piece, index)),
                "rig.weightCopies[{i}] duplicate destination {index} in piece {piece}"
            );
        }
    }
    // Check both orderings of a chain, including cycles. Multiple groups may
    // read the same original as long as their destinations are disjoint.
    for (i, group) in groups.iter().enumerate() {
        ensure!(
            !writers.contains(&(group.piece, group.from)),
            "rig.weightCopies[{i}] source is also a destination"
        );
    }
    Ok(())
}

/// Redirect just the per-record lookup. No weight unpacking, requantization,
/// index-buffer edits or changes to the welded solver's immutable byte table.
pub(super) fn apply(groups: &[Group], ids: &mut [Vec<usize>], skin: &[Mix]) -> Value {
    let mut destinations = 0;
    let mut changed = 0;
    let mut before = 0;
    let mut after = 0;
    let nonzero = |mix: Mix| mix.values.into_iter().filter(|&w| w != 0).count();
    for group in groups {
        let records = &mut ids[group.piece];
        let input = records[group.from];
        let new = skin[input];
        destinations += group.to.len();
        after += nonzero(new) * group.to.len();
        for &index in &group.to {
            let old = skin[records[index]];
            before += nonzero(old);
            if old.joints != new.joints || old.values != new.values {
                changed += 1;
            }
            records[index] = input;
        }
    }
    // The caller verifies every output's zone membership, positive influence
    // count and exact sum before it can publish the report.
    json!({"groups":groups.len(),"destinations":destinations,"changed":changed,
        "nonzeroBefore":before,"nonzeroAfter":after,"quantizedSum":255,"unweighted":0})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_and_destination_limits_apply_across_the_whole_request() {
        let size = MAX_DESTINATIONS + 2;
        let mut source = Source::default();
        source.inline_indices = Some(BTreeMap::from([(0, size)]));
        source.pieces.push(RawPiece {
            vertices: vec![ModelVertex::default(); size],
            ..Default::default()
        });
        let mut rows = (0..MAX_GROUPS)
            .map(|i| Group {
                piece: 0,
                from: 0,
                to: (8 * i + 1..=8 * i + 8).collect(),
            })
            .collect::<Vec<_>>();
        validate(&source, &rows).unwrap();
        rows[0].to.push(size - 1);
        assert!(
            validate(&source, &rows)
                .unwrap_err()
                .to_string()
                .contains("destinations")
        );
        rows[0].to.pop();
        rows.push(Group {
            piece: 0,
            from: 0,
            to: vec![size - 1],
        });
        assert!(
            validate(&source, &rows)
                .unwrap_err()
                .to_string()
                .contains("groups")
        );
        rows.truncate(1);
        source.pieces[0].skin = Some(1);
        assert!(validate(&source, &rows).is_err());
        source.pieces[0].skin = None;
        source.inline_indices.as_mut().unwrap().insert(0, size - 1);
        assert!(validate(&source, &rows).is_err());
    }
}
