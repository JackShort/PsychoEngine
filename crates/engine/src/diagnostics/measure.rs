//! Measurements from the exact ID, depth and count images. Never infer tags
//! from displayed colors or call the runtime again to recreate a pose.
use super::*;
use buffer::{Selection, counts};
use std::collections::BTreeMap;

fn name(out: &Value, tag: u32) -> String {
    if let Some(n) = out["labels"][tag.to_string()].as_str() {
        return n.into();
    }
    if tag == 0 {
        "unlabelled geometry".into()
    } else {
        format!("object_{tag}")
    }
}

#[derive(Default)]
struct Extent {
    min: [u32; 2],
    max: [u32; 2],
    near: f32,
    far: f32,
    count: u32,
}
impl Extent {
    fn add(&mut self, p: [u32; 2], z: f32) {
        if self.count == 0 {
            self.min = p;
            self.max = p;
            self.near = z;
            self.far = z
        }
        self.count += 1;
        for (i, v) in p.into_iter().enumerate() {
            self.min[i] = self.min[i].min(v);
            self.max[i] = self.max[i].max(v)
        }
        self.near = self.near.min(z);
        self.far = self.far.max(z);
    }
    fn rect(&self) -> Option<[u32; 4]> {
        (self.count > 0).then(|| {
            [
                self.min[0],
                self.min[1],
                self.max[0] - self.min[0] + 1,
                self.max[1] - self.min[1] + 1,
            ]
        })
    }
    fn depths(&self) -> Option<[f32; 2]> {
        (self.count > 0).then_some([self.near, self.far])
    }
}

pub(super) fn coverage(out: &mut Value, scope: &str, raw: &[u8], w: u32) {
    let mut objects = BTreeMap::<u32, Extent>::new();
    let mut materials = BTreeMap::<u32, Extent>::new();
    let mut covered = Extent::default();
    let mut selected = Extent::default();
    let subject = Selection::new(&out["subject"]);
    for (i, p) in raw.chunks_exact(16).enumerate() {
        let [tag, kind, depth, _] = counts(p);
        if kind == 0 {
            continue;
        }
        let z = f32::from_bits(depth);
        let xy = [i as u32 % w, i as u32 / w];
        objects.entry(tag).or_default().add(xy, z);
        materials.entry(kind - 1).or_default().add(xy, z);
        covered.add(xy, z);
        if subject.matches(tag, kind) {
            selected.add(xy, z)
        }
    }
    let mut rows = objects
        .into_iter()
        .map(|(tag, b)| {
            json!({"tag":tag,"entity":name(out,tag),"scope":scope,
        "pixels":b.count,"bounds":b.rect(),"axialMetres":b.depths(),"color":preview::palette(tag)})
        })
        .collect::<Vec<_>>();
    rows.sort_by_key(|v| std::cmp::Reverse(v["pixels"].as_u64()));
    out["coverage"][scope] = Value::Array(rows);
    out["materials"][scope]=Value::Array(materials.into_iter().map(|(kind,b)|{
        let slot=match kind{32..=63=>Some(kind-32),64..=191=>Some(kind-64),_=>None};
        let layer=slot.and_then(|s|out["materialTable"].as_array()?.iter().find(|l|l["slot"]==s));
        json!({"material":kind,"scope":scope,"slot":slot,"layer":layer,"pixels":b.count,"bounds":b.rect(),
            "axialMetres":b.depths(),"color":preview::palette(kind)})
    }).collect());
    out["measurements"][scope] = json!({"covered":covered.count,"bounds":covered.rect(),"axialMetres":covered.depths(),
        "subjectPixels":selected.count,"subjectBounds":selected.rect(),"subjectAxialMetres":selected.depths()});
}

pub(super) fn visibility(
    out: &mut Value,
    input: &Value,
    context: &[u8],
    isolated: &[u8],
    w: u32,
) -> Result<()> {
    let subject = Selection::new(&out["subject"]);
    let mut blockers = BTreeMap::<(bool, u32), Extent>::new();
    let mut visible = 0u32;
    let mut projected = Extent::default();
    let mut front = None;
    let mut hidden = None;
    let mut depth_conflicts = 0u32;
    ensure!(context.len() == isolated.len(), "images are not matched");
    for (i, (own, all)) in isolated
        .chunks_exact(16)
        .zip(context.chunks_exact(16))
        .enumerate()
    {
        let [id, kind, z, _] = counts(own);
        if kind == 0 {
            continue;
        }
        ensure!(
            subject.matches(id, kind),
            "isolated pixels outside the requested subject"
        );
        let p = [i as u32 % w, i as u32 / w];
        let depth = f32::from_bits(z);
        projected.add(p, depth);
        let [tag, surface, d, _] = counts(all);
        if surface != 0 && id == tag && subject.matches(tag, surface) {
            visible += 1;
            front.get_or_insert(p);
        } else {
            let nearest = f32::from_bits(d);
            if surface == 0 || nearest > depth + 0.001 {
                depth_conflicts += 1
            }
            blockers
                .entry((surface == 0, tag))
                .or_default()
                .add(p, nearest);
            hidden.get_or_insert(p);
        }
    }
    let total = projected.count;
    let mut rows=blockers.into_iter().map(|((absent,tag),b)|json!({
        "tag":(!absent).then_some(tag),"id":if absent{"uncovered".into()}else{name(out,tag)},
        "pixels":b.count,"coveredFraction":b.count as f64/total as f64,"bounds":b.rect(),
        "axialMetres":(!absent).then(||b.depths()).flatten()
    })).collect::<Vec<_>>();
    rows.sort_by_key(|v| std::cmp::Reverse(v["pixels"].as_u64()));
    let fraction = (total > 0).then(|| visible as f64 / total as f64);
    out["visibleFraction"] = json!(fraction);
    out["occluders"] = Value::Array(rows);
    out["visibility"] = json!({"source":"paired nearest-surface ID and coverage readbacks","available":total>0,
        "projected":total,"visible":visible,"occluded":total-visible,"visibleFraction":fraction,
        "bounds":projected.rect(),"firstVisiblePixel":front,"firstHiddenPixel":hidden,
        "occluderCount":out["occluders"].as_array().unwrap().len(),"depthConflicts":depth_conflicts,
        "minimum":input["args"]["minimum"],"subject":out["subject"]});
    if total == 0 {
        let why = out["pose"]
            .opt("reason")
            .unwrap_or("The subject has no covered pixel inside this viewport")
            .to_string();
        out["visibility"]["reason"] = json!(why);
        if out["verdict"] == "pass" {
            out["verdict"] = json!("unavailable");
            out["reason"] = json!(why);
        }
    } else if depth_conflicts != 0 {
        out["verdict"] = json!("fail");
        out["reason"] = json!("Inconsistent paired depth or coverage");
    } else if let Some(threshold) = input["args"]["minimum"].as_f64() {
        if fraction.unwrap() < threshold {
            out["verdict"] = json!("fail");
            out["reason"] = json!("Subject visibility below the requested minimum");
        }
    }
    Ok(())
}

pub(super) fn pose(out: &mut Value, raw: &[u8], w: u32, h: u32) {
    let minimum = out["pose"]["bounds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| Some((b, b["groundGap"]["metres"].as_f64()?)))
        .min_by(|a, b| a.1.total_cmp(&b.1));
    out["groundGap"] = if let Some((b, _)) = minimum {
        let mut gap = b["groundGap"].clone();
        gap["tag"] = b["tag"].clone();
        gap["entity"] = b["entity"].clone();
        gap["source"] = out["pose"]["source"].clone();
        gap
    } else {
        json!({"metres":null,"reason":out["pose"].opt("reason").or_else(||out["pose"]["bounds"][0]["groundGap"].opt("reason")).unwrap_or("No ground surface")})
    };
    let mut joints = out["pose"]["joints"].take();
    for j in joints.as_array_mut().into_iter().flatten() {
        let p = &j["projected"];
        let (Some(x), Some(y), Some(t)) = (
            p["pixel"][0].as_f64(),
            p["pixel"][1].as_f64(),
            p["axialMetres"].as_f64(),
        ) else {
            continue;
        };
        if !(0.0..f64::from(w)).contains(&x)
            || !(0.0..f64::from(h)).contains(&y)
            || p["inside"] != true
        {
            continue;
        }
        let i = (x as u32 + y as u32 * w) as usize;
        let [tag, kind, z, _] = counts(&raw[i * 16..]);
        if kind != 0 {
            let depth = f32::from_bits(z);
            j["front"] = json!({"tag":tag,"entity":name(out,tag),"material":kind-1,"axialMetres":depth,
                "sameObject":j["tag"]==tag,"jointBehindMetres":t-depth as f64});
        }
    }
    out["pose"]["joints"] = joints;
    out["jointCount"] = out["pose"]["jointCount"].clone();
}

pub(super) fn cost(out: &mut Value, scope: &str, raw: &[u8], sight: &[u8]) {
    let mut sums = [0u64; 4];
    let mut peak = [0u32; 4];
    let mut touched = 0;
    let mut mismatches = 0;
    let mut histogram = [0u32; 10];
    for (cost, mask) in raw.chunks_exact(16).zip(sight.chunks_exact(16)) {
        let pixel = counts(cost);
        for c in 0..4 {
            sums[c] += u64::from(pixel[c]);
            peak[c] = peak[c].max(pixel[c]);
        }
        if pixel[0] > 0 {
            touched += 1
        }
        if (pixel[2] > 0) != (counts(mask)[1] != 0) {
            mismatches += 1
        }
        histogram[pixel[0].min(9) as usize] += 1;
    }
    let names = |[r, c, f, m]: [u64; 4]| json!({"raster":r,"covered":c,"front":f,"mapped":m});
    out["measurements"][scope]["cost"] = json!({"source":buffer::source("cost"),"total":names(sums),
        "maxPerPixel":names(peak.map(u64::from)),"rasterPixels":touched,"frontMismatchPixels":mismatches,
        "rasterHistogram0Through9Plus":histogram,"rasterPerTouchedPixel":(touched>0).then(||sums[0]as f64/touched as f64)});
    if mismatches != 0 {
        out["verdict"] = json!("fail");
        out["reason"] =
            json!("Diagnostic front counters disagree with the independent surface coverage mask");
    }
}

pub(super) fn tone(out: &mut Value, scope: &str, rgba: &[u8], raw: &[u8]) {
    let subject = Selection::new(&out["subject"]);
    let mut n = 0usize;
    let mut sums = [0u64; 3];
    let mut mean = 0.;
    let mut m2 = 0.;
    let mut high = 0;
    let mut black = 0;
    for (p, sight) in rgba.chunks_exact(4).zip(raw.chunks_exact(16)) {
        let [tag, kind, ..] = counts(sight);
        if kind == 0 || subject.lo != 0 && !subject.matches(tag, kind) {
            continue;
        }
        for i in 0..3 {
            sums[i] += u64::from(p[i])
        }
        if p[..3].iter().any(|&c| c >= 254) {
            high += 1
        }
        if p[..3].iter().all(|&c| c < 2) {
            black += 1
        }
        let l = (0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64) / 255.;
        n += 1;
        let dx = l - mean;
        mean += dx / n as f64;
        m2 += dx * (l - mean);
    }
    out["measurements"][scope]["tone"] = if n == 0 {
        json!({"pixels":0,"reason":"No visible selected surface"})
    } else {
        json!({"pixels":n,"space":"nearest color preview, display sRGB 0–255","selection":if subject.lo!=0{"subject"}else{"covered"},
            "rgb":sums.map(|x|x as f64/n as f64),"luma":mean,"rmsContrast":(m2/n as f64).max(0.).sqrt(),
            "clippedFraction":high as f64/n as f64,"blackFraction":black as f64/n as f64})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sight(pixels: &[(u32, u32, f32)]) -> Vec<u8> {
        pixels
            .iter()
            .flat_map(|(tag, kind, depth)| [*tag, *kind, depth.to_bits(), 0])
            .flat_map(u32::to_le_bytes)
            .collect()
    }
    #[test]
    fn distinguish_partial_full_and_absent() {
        let own = sight(&[(77, 1, 6.0); 4]);
        let mut out =
            json!({"verdict":"pass","subject":{"low":77,"high":77},"labels":{"9":"screen"}});
        let mixed = sight(&[(77, 1, 6.0), (9, 2, 4.0), (9, 2, 3.0), (0, 1, 2.0)]);
        visibility(&mut out, &json!({}), &mixed, &own, 2).unwrap();
        assert_eq!(out["visibleFraction"], 0.25);
        assert_eq!(out["occluders"][0]["id"], "screen");
        assert_eq!(out["occluders"][0]["coveredFraction"], 0.5);
        let hidden = sight(&[(9, 1, 2.0); 4]);
        visibility(&mut out, &json!({"args":{"minimum":0.1}}), &hidden, &own, 2).unwrap();
        assert_eq!(out["visibleFraction"], 0.);
        assert_eq!(out["verdict"], "fail");
        let empty = vec![0u8; 64];
        out["verdict"] = json!("pass");
        visibility(&mut out, &json!({}), &hidden, &empty, 2).unwrap();
        assert_eq!(out["visibleFraction"], Value::Null);
        assert_eq!(out["verdict"], "unavailable");
    }
}
