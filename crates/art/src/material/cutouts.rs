//! Recover a row-major cutout grid from real coverage. A transparent
//! gutter is safer than a nominal cell that clips a branch or leaf.
//! A sheet with several plausible layouts keeps its authored mapping.

#[derive(Debug)]
struct Island {
    x: usize,
    u: usize,
    y: usize,
    v: usize,
    stem: usize,
}

/// Input is one row-major byte per sample. Returns normalized
/// [left, top, right, bottom] rectangles, or None for an ambiguous sheet.
/// A single vertical stem is expected at the bottom of each silhouette.
/// The scan is bounded to the Standard tier and runs only during cooking.
pub fn grid(
    alpha: &[u8],
    width: usize,
    height: usize,
    cols: usize,
    rows: usize,
) -> Option<Vec<[f32; 4]>> {
    fit(alpha, width, height, cols, rows).map(|v| v.0)
}

fn fit(
    alpha: &[u8],
    width: usize,
    height: usize,
    cols: usize,
    rows: usize,
) -> Option<(Vec<[f32; 4]>, bool)> {
    let mut crosses = false;
    let expected = cols.checked_mul(rows)?;
    if !(1..=64).contains(&expected)
        || !(8..=512).contains(&width)
        || !(8..=512).contains(&height)
        || alpha.len() != width * height
    {
        return None;
    }
    // Preserve the low-coverage fringe that survives minification.
    let mut mask = alpha.iter().map(|&n| n >= 38).collect::<Vec<_>>();
    let mut islands = Vec::with_capacity(expected);
    let mut queue = Vec::new();
    let mut kept = 0;
    let mut noise = 0;
    for first in 0..mask.len() {
        if !mask[first] {
            continue;
        }
        queue.clear();
        queue.push(first);
        mask[first] = false;
        let (mut x, mut y, mut u, mut v) = (width, height, 0, 0);
        let mut index = 0;
        while index < queue.len() {
            let k = queue[index];
            index += 1;
            let (a, b) = (k % width, k / width);
            x = x.min(a);
            y = y.min(b);
            u = u.max(a + 1);
            v = v.max(b + 1);
            // Eight-neighbor connectivity. Clip each axis separately.
            for j in b.saturating_sub(1)..=(b + 1).min(height - 1) {
                for i in a.saturating_sub(1)..=(a + 1).min(width - 1) {
                    let p = j * width + i;
                    if mask[p] {
                        mask[p] = false;
                        queue.push(p);
                    }
                }
            }
        }
        if queue.len() < (mask.len() / 1024).max(8) {
            noise += queue.len();
            continue;
        }
        if islands.len() >= expected || u - x < 2 || v - y < 2 {
            return None;
        }
        // The stem can be quite far from the center of a broad crown.
        // Use its mean position in the lowest sixteenth, rounded once.
        let strip = v - ((v - y) / 16).max(1);
        let mut count = 0;
        let mut sum = 0;
        for &k in &queue {
            if k / width >= strip {
                count += 1;
                sum += k % width;
            }
        }
        let stem = (sum + count / 2) / count;
        islands.push(Island { x, y, u, v, stem });
        kept += queue.len();
    }
    if islands.len() != expected || noise * 49 > kept {
        return None;
    }
    islands.sort_by_key(|s| s.y + s.v);
    let mut output = Vec::with_capacity(expected);
    for row in 0..rows {
        let i = row * cols;
        islands[i..i + cols].sort_by_key(|s| s.x);
        let top = islands[i..i + cols].iter().map(|s| s.y).min()?;
        let bottom = islands[i..i + cols].iter().map(|s| s.v).max()?;
        // Split gaps between neighboring components. Rectangles that
        // overlap an unrelated island could cause a second, detached tip.
        let lo = if row == 0 {
            top.min((height / 256).max(1))
        } else {
            split(islands[i - cols..i].iter().map(|s| s.v).max()?, top)?
        };
        let hi = if row + 1 == rows {
            bottom.max(height - (height / 256).max(1))
        } else {
            split(
                bottom,
                islands[i + cols..i + cols * 2].iter().map(|s| s.y).min()?,
            )?
        };
        for j in i..i + cols {
            let s = &islands[j];
            // A regular layout with authored gutters needs no correction.
            let col = j - i;
            crosses |= s.x * cols < width * col
                || s.u * cols > width * (col + 1)
                || s.y * rows < height * row
                || s.v * rows > height * (row + 1);
            let left = if j == i {
                s.x.min((width / 256).max(1))
            } else {
                split(islands[j - 1].u, s.x)?
            };
            let right = if j + 1 == i + cols {
                s.u.max(width - (width / 256).max(1))
            } else {
                split(s.u, islands[j + 1].x)?
            };
            let radius = (s.stem - s.x).max(s.u - s.stem) + ((s.u - s.x) / 12).max(2);
            let x = left.max(s.stem.saturating_sub(radius));
            let u = right.min(s.stem + radius);
            let y = lo.max(s.y.saturating_sub(((s.v - s.y) / 12).max(2)));
            let v = hi.min(s.v + (height / 128).max(1));
            output.push([
                x as f32 / width as f32,
                y as f32 / height as f32,
                u as f32 / width as f32,
                v as f32 / height as f32,
            ]);
        }
    }
    Some((output, crosses))
}

fn split(end: usize, start: usize) -> Option<usize> {
    (end <= start).then_some((end + start) / 2)
}

/// Resolve a fixed-size card sheet in the packaged surface metadata.
/// Top-level overrides take precedence over local and Fab import recipes.
/// A false value keeps the original UVs. True requires a successful fit.
/// An array selects authored UVs directly, with one rectangle per card.
/// Otherwise only a detected silhouette crossing a grid line opts in.
pub fn resolve<const N: usize>(
    metadata: &serde_json::Value,
    slot: u32,
    columns: usize,
    load: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<Option<[[f32; 4]; N]>, String> {
    use serde_json::Value;
    if N == 0 || N > 64 || columns == 0 || N % columns != 0 {
        return Err("invalid cutout grid dimensions".into());
    }
    let mode = metadata
        .get("cardAtlas")
        .or_else(|| metadata.pointer("/recipe/cardAtlas"))
        .or_else(|| metadata.pointer("/settings/cardAtlas"));
    let strict = match mode {
        Some(Value::Bool(false)) => return Ok(None),
        Some(Value::Bool(true)) => true,
        Some(Value::Array(regions)) => {
            if regions.len() != N {
                return Err(format!("cardAtlas expects {N} rectangles"));
            }
            let mut output = [[0.; 4]; N];
            for (i, (dst, r)) in output.iter_mut().zip(regions).enumerate() {
                let rect: [f32; 4] = serde_json::from_value(r.clone())
                    .map_err(|_| format!("invalid cardAtlas rectangle {i}"))?;
                if !rect.into_iter().all(|x| (0.0..=1.0).contains(&x))
                    || rect[0] >= rect[2]
                    || rect[1] >= rect[3]
                {
                    return Err(format!(
                        "cardAtlas rectangle {i} must have positive area inside [0,1]"
                    ));
                }
                *dst = rect;
            }
            return Ok(Some(output));
        }
        Some(_) => return Err("cardAtlas expects a boolean or an array of UV rectangles".into()),
        None => false,
    };
    let bytes = load()?;
    let tiles = super::parse(&bytes)?;
    let source = tiles
        .iter()
        .filter(|t| {
            t.slot == slot
                && t.edge <= 512
                && t.flags & super::ALPHA != 0
                && (strict || t.flags & super::LEAVES != 0)
        })
        .max_by_key(|t| t.edge);
    let Some(tile) = source else {
        return if strict {
            Err(format!("cardAtlas needs a cutout surface at slot {slot}"))
        } else {
            Ok(None)
        };
    };
    let size = tile.edge as usize;
    let count = size * size;
    let packed = miniz_oxide::inflate::decompress_to_vec_with_limit(tile.extra, count * 2)
        .map_err(|_| "invalid cutout opacity stream")?;
    if packed.len() != count * 2 {
        return Err("invalid cutout opacity length".into());
    }
    let opacity = packed.iter().step_by(2).copied().collect::<Vec<_>>();
    match fit(&opacity, size, size, columns, N / columns) {
        Some((rects, crosses)) if strict || crosses => Ok(Some(
            rects.try_into().map_err(|_| "invalid cutout grid count")?,
        )),
        None if strict => Err(format!(
            "cannot isolate {N} cutouts. Supply cardAtlas rectangles or false"
        )),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(a: &mut [u8], w: usize, x: usize, y: usize, u: usize, v: usize) {
        for j in y..v {
            a[j * w + x..j * w + u].fill(200)
        }
    }

    #[test]
    fn recover_uneven_columns_without_clipping_a_branch() {
        let mut alpha = vec![0; 64 * 64];
        // The lower left branch crosses the nominal middle of the sheet.
        rect(&mut alpha, 64, 2, 3, 17, 26);
        rect(&mut alpha, 64, 22, 2, 64, 25);
        rect(&mut alpha, 64, 1, 36, 42, 57);
        rect(&mut alpha, 64, 20, 56, 24, 64);
        rect(&mut alpha, 64, 48, 36, 63, 58);
        alpha[31 * 64 + 31] = 211; // tiny detached speck
        let crops = grid(&alpha, 64, 64, 2, 2).unwrap();
        assert_eq!(crops.len(), 4);
        assert!(crops[0][2] < 0.5 && crops[2][2] > 0.5);
        assert_eq!(crops[1][2], 1.);
        assert_eq!(crops[2][3], 1.);
        for (i, &a) in alpha.iter().enumerate() {
            if a != 200 {
                continue;
            }
            let x = (i % 64) as f32 / 64.;
            let y = (i / 64) as f32 / 64.;
            let count = crops
                .iter()
                .filter(|q| q[0] <= x && x < q[2] && q[1] <= y && y < q[3])
                .count();
            assert_eq!(count, 1);
        }
    }

    #[test]
    fn reject_touching_or_ambiguous_silhouettes() {
        let mut mask = vec![0; 32 * 32];
        rect(&mut mask, 32, 1, 1, 10, 9);
        rect(&mut mask, 32, 10, 9, 23, 28); // eight-neighbor contact
        assert!(grid(&mask, 32, 32, 2, 1).is_none());
        mask.fill(0);
        rect(&mut mask, 32, 1, 1, 15, 9);
        rect(&mut mask, 32, 9, 17, 22, 29); // overlapping x extents
        assert!(grid(&mask, 32, 32, 2, 1).is_none());
        assert!(grid(&mask, 32, 32, 1, 2).is_some());
        mask.fill(37);
        assert!(grid(&mask, 32, 32, 1, 1).is_none());
    }

    #[test]
    fn validate_dimensions_and_clip_at_row_edges() {
        let mut a = vec![0; 48 * 16];
        rect(&mut a, 48, 0, 2, 7, 14);
        rect(&mut a, 48, 42, 3, 48, 15);
        assert!(grid(&a, 48, 16, 2, 1).is_some());
        assert!(grid(&a, 48, 16, 0, 1).is_none());
        assert!(grid(&a, 48, 16, usize::MAX, 2).is_none());
        assert!(grid(&a, usize::MAX, 16, 1, 2).is_none());
        assert!(grid(&a[..50], 48, 16, 2, 1).is_none());
    }

    fn encoded(alpha: &[u8], flags: u32) -> Vec<u8> {
        let raw = alpha.iter().flat_map(|&a| [a, 255]).collect::<Vec<_>>();
        let bytes = miniz_oxide::deflate::compress_to_vec(&raw, 1);
        let mut out = b"MAT1".to_vec();
        for n in [7, 64, flags, 0, 0, bytes.len() as u32] {
            out.extend(n.to_le_bytes())
        }
        out.extend(bytes);
        out
    }

    #[test]
    fn keep_regular_sheet_and_require_explicit_ambiguous_choice() {
        use serde_json::json;
        const FLAGS: u32 = super::super::ALPHA | super::super::LEAVES;
        let mut a = vec![0; 4096];
        rect(&mut a, 64, 1, 2, 14, 50);
        rect(&mut a, 64, 36, 2, 55, 55);
        let assets = || Ok(encoded(&a, FLAGS));
        assert_eq!(resolve::<2>(&json!({}), 7, 2, assets).unwrap(), None);
        assert!(
            resolve::<2>(&json!({"settings":{"cardAtlas":true}}), 7, 2, assets)
                .unwrap()
                .is_some()
        );
        a.fill(0);
        rect(&mut a, 64, 1, 2, 39, 50);
        rect(&mut a, 64, 46, 1, 60, 54);
        assert!(
            resolve::<2>(&json!({}), 7, 2, || Ok(encoded(&a, FLAGS)))
                .unwrap()
                .is_some()
        );
        assert!(
            resolve::<2>(&json!({}), 7, 2, || Ok(encoded(&a, super::super::ALPHA)))
                .unwrap()
                .is_none()
        );
        assert!(
            resolve::<2>(&json!({}), 11, 2, || Ok(encoded(&a, FLAGS)))
                .unwrap()
                .is_none()
        );
        rect(&mut a, 64, 25, 22, 55, 40);
        assert!(
            resolve::<2>(&json!({"recipe":{"cardAtlas":true}}), 7, 2, || Ok(encoded(
                &a, FLAGS
            )))
            .is_err()
        );
        assert!(
            resolve::<2>(&json!({}), 7, 2, || Ok(encoded(&a, FLAGS)))
                .unwrap()
                .is_none()
        );
        assert!(resolve::<2>(&json!({}), 7, 2, || Ok(encoded(&a[..4000], FLAGS))).is_err());
    }

    #[test]
    fn authored_regions_keep_order_and_take_precedence() {
        use serde_json::json;
        let original = [[0.25, 0., 1., 1.], [0., 0., 0.25, 1.]];
        let source =
            || -> Result<Vec<u8>, String> { panic!("no source reads for authored choices") };
        let meta = json!({"cardAtlas":false,"recipe":{"cardAtlas":original}});
        assert!(resolve::<2>(&meta, 7, 2, source).unwrap().is_none());
        let meta = json!({"cardAtlas":original,"settings":{"cardAtlas":true}});
        assert_eq!(resolve::<2>(&meta, 7, 2, source).unwrap(), Some(original));
        let meta = json!({"recipe":{"cardAtlas":original}});
        assert_eq!(resolve::<2>(&meta, 7, 2, source).unwrap(), Some(original));
        for invalid in [
            json!(42),
            json!(null),
            json!([]),
            json!([[0., 0., 0., 1.], [0., 0., 1., 1.]]),
            json!([[0., 1., 1., 0.], [0., 0., 1., 1.]]),
            json!([[-1., 0., 1., 1.], [0., 0., 1., 1.]]),
        ] {
            assert!(resolve::<2>(&json!({"cardAtlas":invalid}), 7, 2, source).is_err());
        }
    }
}
