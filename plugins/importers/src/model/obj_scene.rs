//! Wavefront OBJ geometry with MTL materials. Both are plain text read from
//! the bounded in-memory archive. An OBJ has no transforms, skins or clips, so
//! each named object or group becomes one rigid node at the origin. Lines,
//! points, curves and free-form surfaces are disclosed and skipped.
use super::*;
use image::RgbaImage;
use std::collections::HashMap;

const MAX_LINE: usize = 1 << 20;
const MAX_ELEMENTS: usize = 200_000_000;
const MAX_CORNERS: usize = 65_536;
pub(super) const MAX_EAR_CORNERS: usize = 32;
const MAX_MATERIALS: usize = 16_384;
const MAX_LIBRARIES: usize = 256;
const MAX_NAME: usize = 256;
const NONE: u32 = u32::MAX;
const FLAT: u32 = 1 << 31;

/// One statement per logical line. A trailing backslash continues a line.
/// Invalid UTF-8 in a name is replaced, never rejected or trusted as a path.
fn statements(
    bytes: &[u8],
    kind: &str,
    mut each: impl FnMut(&str, &str) -> Result<()>,
) -> Result<()> {
    let mut pending = String::new();
    for (number, raw) in bytes.split(|&b| b == b'\n').enumerate() {
        ensure!(
            raw.len() <= MAX_LINE && pending.len() <= MAX_LINE,
            "{kind} line {} is longer than {MAX_LINE} bytes",
            number + 1
        );
        let text = String::from_utf8_lossy(raw);
        let text = text.trim_end_matches(['\r', ' ', '\t']);
        if let Some(head) = text.strip_suffix('\\') {
            pending.push_str(head);
            pending.push(' ');
            continue;
        }
        pending.push_str(text);
        let whole = std::mem::take(&mut pending);
        let line = whole.trim();
        let line = match line.find('#') {
            Some(0) => "",
            Some(i) if line.as_bytes()[i - 1].is_ascii_whitespace() => &line[..i],
            _ => line,
        }
        .trim();
        if line.is_empty() {
            continue;
        }
        let (key, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        each(key, rest.trim()).with_context(|| format!("{kind} line {}", number + 1))?;
    }
    Ok(())
}
fn short(token: &str) -> String {
    token.chars().take(32).collect()
}
fn number(token: &str) -> Result<f32> {
    token
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
        .with_context(|| format!("invalid number {:?}", short(token)))
}
/// Read at least `required` and at most `N` numbers. Extra tokens are ignored.
fn numbers<const N: usize>(rest: &str, required: usize, default: f32) -> Result<[f32; N]> {
    let mut out = [default; N];
    let mut count = 0;
    for (slot, token) in out.iter_mut().zip(rest.split_whitespace()) {
        *slot = number(token)?;
        count += 1;
    }
    ensure!(count >= required, "expected {required} numbers");
    Ok(out)
}
fn name(rest: &str) -> String {
    rest.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_NAME)
        .collect()
}
/// OBJ indices are one-based. Negative values count back from the newest element.
fn index(token: &str, count: usize) -> Result<u32> {
    let i: i64 = token
        .parse()
        .ok()
        .with_context(|| format!("invalid face index {:?}", short(token)))?;
    let resolved = if i < 0 { count as i64 + i } else { i - 1 };
    ensure!(
        i != 0 && (0..count as i64).contains(&resolved),
        "face index {i} is outside the {count} elements defined so far"
    );
    Ok(resolved as u32)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Corner {
    v: u32,
    t: u32,
    n: u32,
    /// Zero with an authored normal. Otherwise a smoothing group, or
    /// `FLAT | triangle` so a faceted triangle shares nothing.
    tag: u32,
}

/// Ear clipping in the polygon's own plane. A fan is the fallback for
/// degenerate input and for polygons above the quadratic work bound.
pub(super) fn triangulate(points: &[Vec3], out: &mut Vec<[usize; 3]>) -> bool {
    let n = points.len();
    out.clear();
    let fan = |out: &mut Vec<[usize; 3]>, list: &[usize]| {
        for i in 1..list.len().saturating_sub(1) {
            out.push([list[0], list[i], list[i + 1]]);
        }
    };
    let all = (0..n).collect::<Vec<_>>();
    if n <= 3 {
        fan(out, &all);
        return true;
    }
    let mut normal = Vec3::ZERO;
    for i in 0..n {
        let (a, b) = (points[i], points[(i + 1) % n]);
        normal += Vec3::new(
            (a.y - b.y) * (a.z + b.z),
            (a.z - b.z) * (a.x + b.x),
            (a.x - b.x) * (a.y + b.y),
        );
    }
    if n > MAX_EAR_CORNERS || !normal.is_finite() || normal.length_squared() <= 1e-30 {
        fan(out, &all);
        return n <= MAX_EAR_CORNERS;
    }
    let axis = normal.abs();
    // Mirror one axis for a back-facing plane so the outline stays counterclockwise.
    let flat = |p: Vec3| -> Vec2 {
        if axis.x >= axis.y && axis.x >= axis.z {
            Vec2::new(p.y * normal.x.signum(), p.z)
        } else if axis.y >= axis.z {
            Vec2::new(p.z * normal.y.signum(), p.x)
        } else {
            Vec2::new(p.x * normal.z.signum(), p.y)
        }
    };
    let plane = points.iter().map(|&p| flat(p)).collect::<Vec<_>>();
    let cross = |a: Vec2, b: Vec2, c: Vec2| (b - a).perp_dot(c - a);
    let mut left = all;
    while left.len() > 3 {
        let m = left.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (
                plane[left[(i + m - 1) % m]],
                plane[left[i]],
                plane[left[(i + 1) % m]],
            );
            cross(a, b, c) > 0.
                && left.iter().all(|&k| {
                    let p = plane[k];
                    p == a
                        || p == b
                        || p == c
                        || !(cross(a, b, p) >= 0. && cross(b, c, p) >= 0. && cross(c, a, p) >= 0.)
                })
        });
        let Some(i) = ear else {
            fan(out, &left);
            return true;
        };
        out.push([left[(i + m - 1) % m], left[i], left[(i + 1) % m]]);
        left.remove(i);
    }
    out.push([left[0], left[1], left[2]]);
    true
}

#[derive(Clone, Default)]
struct Link {
    path: String,
    /// `-bm`, `-s` and `-o` from the statement. Other options have no
    /// equivalent in the cooked material and are skipped.
    strength: f32,
    scale: [f32; 2],
    offset: [f32; 2],
}
impl Link {
    fn parse(rest: &str) -> Result<Self> {
        let mut link = Link {
            strength: 1.,
            scale: [1.; 2],
            ..Default::default()
        };
        let mut left = rest.trim();
        while left.starts_with('-') {
            let (option, after) = left.split_once(char::is_whitespace).unwrap_or((left, ""));
            let (fixed, extra) = match option.to_ascii_lowercase().as_str() {
                "-blendu" | "-blendv" | "-clamp" | "-cc" | "-imfchan" | "-type" | "-texres"
                | "-boost" | "-bm" => (1, 0),
                "-mm" => (2, 0),
                "-o" | "-s" | "-t" => (1, 2),
                _ => break,
            };
            let mut values = [0f32; 3];
            let mut count = 0;
            let mut tail = after.trim_start();
            for slot in 0..fixed + extra {
                let (token, next) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
                let value = token.parse::<f32>().ok().filter(|v| v.is_finite());
                if slot >= fixed && value.is_none() {
                    break;
                }
                ensure!(!token.is_empty(), "texture option {option} lacks a value");
                values[slot.min(2)] = value.unwrap_or(0.);
                count += 1;
                tail = next.trim_start();
            }
            match option.to_ascii_lowercase().as_str() {
                "-bm" => link.strength = values[0],
                "-s" => link.scale = [values[0], if count > 1 { values[1] } else { 1. }],
                "-o" => link.offset = [values[0], if count > 1 { values[1] } else { 0. }],
                _ => {}
            }
            left = tail;
        }
        ensure!(
            !left.is_empty() && left.len() <= 2048,
            "texture statement lacks a usable filename"
        );
        ensure!(
            link.strength.abs() <= 64.
                && link.scale.iter().chain(&link.offset).all(|v| v.abs() <= 1.0e6),
            "texture option out of range"
        );
        link.path = left.to_string();
        Ok(link)
    }
}
#[derive(Clone, Default)]
struct Mtl {
    diffuse: Option<[f32; 3]>,
    emission: Option<[f32; 3]>,
    exponent: Option<f32>,
    opacity: Option<f32>,
    roughness: Option<f32>,
    metallic: Option<f32>,
    maps: BTreeMap<&'static str, Link>,
}
/// `Kd 0.8` is grey and `Kd r g b` a colour. Spectral and CIE forms name a
/// curve file or another colour space and are left at the default.
fn rgb(rest: &str) -> Result<Option<[f32; 3]>> {
    let first = rest.split_whitespace().next().unwrap_or("");
    if first.eq_ignore_ascii_case("spectral") || first.eq_ignore_ascii_case("xyz") {
        return Ok(None);
    }
    let count = rest.split_whitespace().count();
    let [r, g, b] = numbers::<3>(rest, 1, 0.)?;
    Ok(Some(if count < 3 { [r; 3] } else { [r, g, b] }))
}
fn library(
    bytes: &[u8],
    file: &str,
    out: &mut BTreeMap<String, (Mtl, String)>,
    warnings: &mut BTreeSet<String>,
) -> Result<()> {
    let mut current: Option<String> = None;
    statements(bytes, "MTL", |key, rest| {
        let key = key.to_ascii_lowercase();
        if key == "newmtl" {
            let id = name(rest);
            ensure!(!id.is_empty(), "newmtl needs a name");
            ensure!(
                out.len() < MAX_MATERIALS || out.contains_key(&id),
                "more than {MAX_MATERIALS} MTL materials"
            );
            // The first definition wins, as in common viewers.
            out.entry(id.clone())
                .or_insert_with(|| (Mtl::default(), file.to_string()));
            current = Some(id);
            return Ok(());
        }
        let Some(m) = current.as_ref().and_then(|id| out.get_mut(id)) else {
            return Ok(());
        };
        if m.1 != file {
            return Ok(());
        }
        let m = &mut m.0;
        let unit = |rest: &str| -> Result<f32> { Ok(numbers::<1>(rest, 1, 0.)?[0]) };
        let map = match key.as_str() {
            "kd" => {
                m.diffuse = rgb(rest)?;
                return Ok(());
            }
            "ke" => {
                m.emission = rgb(rest)?;
                return Ok(());
            }
            "ns" => {
                m.exponent = Some(unit(rest)?);
                return Ok(());
            }
            "d" => {
                // `d -halo 0.5` fades by view angle. Keep the scalar.
                let value = rest.trim_start_matches("-halo").trim();
                m.opacity = Some(unit(value)?);
                return Ok(());
            }
            "tr" => {
                m.opacity = Some(1. - unit(rest)?);
                return Ok(());
            }
            "pr" => {
                m.roughness = Some(unit(rest)?);
                return Ok(());
            }
            "pm" => {
                m.metallic = Some(unit(rest)?);
                return Ok(());
            }
            "map_kd" => "color",
            "map_ke" => "emissive",
            "map_d" => "alpha",
            "map_bump" | "bump" | "norm" | "map_kn" => "normal",
            "map_pr" => "roughness",
            "map_pm" => "metallic",
            "map_ns" => "gloss",
            "map_ka" => "ambient",
            "disp" | "decal" | "refl" | "map_ks" | "map_ps" => {
                warnings.insert(format!(
                    "MTL {key} maps have no cooked channel and are skipped."
                ));
                return Ok(());
            }
            _ => return Ok(()),
        };
        // `norm` is the explicit PBR normal map and wins over a bump link.
        if map == "normal" && key != "norm" && m.maps.contains_key("normal") {
            return Ok(());
        }
        m.maps.insert(map, Link::parse(rest)?);
        Ok(())
    })
}

/// A height field in `bump` cannot stand in for a tangent-space normal map.
fn grey(image: &RgbaImage) -> bool {
    image
        .pixels()
        .all(|p| p[0].abs_diff(p[1]) <= 2 && p[1].abs_diff(p[2]) <= 2)
}

fn material(
    source: &mut Source,
    id: &str,
    mtl: Option<&(Mtl, String)>,
    multiple: bool,
    files: &Files,
    file: &str,
    settings: &Value,
) -> Result<Finish> {
    let mut finish = Finish {
        roughness: 0.65,
        ..Default::default()
    };
    let unit = |v: f32| v.clamp(0., 1.);
    if let Some((m, _)) = mtl {
        let [r, g, b] = m.diffuse.unwrap_or([0.8; 3]).map(unit);
        finish.color = [r, g, b, unit(m.opacity.unwrap_or(1.))];
        // Blender writes Ns = 1000 (1 - roughness)^2. An explicit Pr wins.
        if let Some(ns) = m.exponent {
            finish.roughness = 1. - (ns.clamp(0., 1000.) / 1000.).sqrt();
        }
        if let Some(pr) = m.roughness {
            finish.roughness = unit(pr);
        }
        finish.metallic = unit(m.metallic.unwrap_or(0.));
        finish.glow = m.emission.unwrap_or([0.; 3]).map(|v| v.clamp(0., 128.));
        finish.blend = finish.color[3] < 0.999;
    } else {
        finish.color = [0.8, 0.8, 0.8, 1.];
    }
    let (mut maps, base) = maps::load(source, settings, id, |source| {
        let mut get = |key: &str, map: &str, suffixes: &[&str]| -> Result<Option<RgbaImage>> {
            if settings["maps"].get(key).is_some()
                || settings["materials"]
                    .get(id)
                    .and_then(|v| v.get(key))
                    .is_some()
            {
                return Ok(None);
            }
            let link = mtl.and_then(|(m, from)| m.maps.get(map).map(|l| (l, from)));
            if let Some((link, from)) = link {
                if let Some(bytes) = lookup(files, from, &link.path) {
                    return Ok(Some(source.decode(bytes)?));
                }
            }
            // Search archive names only when no library describes this
            // material. A defined material without a map is meant to be plain.
            if mtl.is_none() && !suffixes.is_empty() {
                if let Some((_, bytes)) = fbx_scene::fallback(files, id, suffixes, multiple) {
                    return Ok(Some(source.decode(bytes)?));
                }
            }
            if link.is_some() {
                source.warnings.insert(format!(
                    "{id} has an unresolved {key} map. Supply settings.materials.{id}.{key}."
                ));
            }
            Ok(None)
        };
        let mut maps = maps::Textures::default();
        maps.data.color = get(
            "color",
            "color",
            &[
                "_b",
                "_bc",
                "_d",
                "diffuse",
                "albedo",
                "basecolor",
                "base_color",
                "_color",
                "_col",
            ],
        )?;
        maps.data.orm = get(
            "orm",
            "orm",
            &[
                "_orm",
                "_arm",
                "_occlusionroughnessmetallic",
                "_occlusion_roughness_metallic",
            ],
        )?;
        maps.data.normal = get(
            "normal",
            "normal",
            &[
                "_n",
                "_nor",
                "_norm",
                "normal",
                "normalgl",
                "normaldx",
                "normal_map",
            ],
        )?;
        let height = maps.data.normal.as_ref().is_some_and(grey);
        if height {
            maps.data.normal = None;
        }
        let strength = mtl
            .and_then(|(m, _)| m.maps.get("normal"))
            .map_or(1., |l| l.strength);
        if let Some(normal) = maps.data.normal.as_mut().filter(|_| strength != 1.) {
            for p in normal.pixels_mut() {
                for c in 0..2 {
                    p[c] = ((p[c] as f32 - 128.) * strength + 128.)
                        .round()
                        .clamp(0., 255.) as u8;
                }
            }
        }
        maps.data.roughness = get("roughness", "roughness", &["_r", "_rough", "roughness"])?;
        // `map_Ns` and `map_Ka` are gloss and ambient colour by definition.
        // Use one only when the linked file states the PBR role instead.
        let stated = |map: &str, roles: &[&str]| {
            mtl.and_then(|(m, _)| m.maps.get(map))
                .is_some_and(|l| fbx_scene::role(&l.path, roles))
        };
        if maps.data.roughness.is_none() && stated("gloss", &["roughness", "rough"]) {
            maps.data.roughness = get("roughness", "gloss", &[])?;
        }
        maps.data.metallic = get(
            "metallic",
            "metallic",
            &["_m", "metalness", "metallic", "_metal"],
        )?;
        maps.data.ao = if stated("ambient", &["ao", "occlusion", "ambientocclusion"]) {
            get("occlusion", "ambient", &["_ao", "occlusion"])?
        } else {
            get("occlusion", "occlusion", &["_ao", "occlusion"])?
        };
        maps.data.alpha = get("alpha", "alpha", &["_opacity", "_alpha", "_mask"])?;
        maps.emissive = get(
            "emissive",
            "emissive",
            &["_e", "_emission", "_emissive", "_glow"],
        )?;
        if height {
            source.warnings.insert(format!(
                "{id} links a greyscale height map as bump. Supply a tangent-space normal map in settings.materials.{id}.normal."
            ));
        }
        maps.override_maps(source, files, file, settings, id)?;
        Ok(maps)
    })?;
    if let Some(image) = &base.as_ref().unwrap_or(&maps).data.color {
        finish.color[..3].fill(1.);
        maps.alpha =
            maps.alpha || (image.pixels().any(|c| c[3] < 64) && image.pixels().any(|c| c[3] > 192))
    }
    if maps.data.alpha.is_some() {
        maps.alpha = true;
    }
    if maps.data.orm.is_some() || maps.data.roughness.is_some() {
        finish.roughness = 1.;
    }
    if maps.data.orm.is_some() || maps.data.metallic.is_some() {
        finish.metallic = 1.;
    }
    if maps.emissive.is_some() && Vec3::from_array(finish.glow).max_element() < 0.001 {
        finish.glow = [1.; 3];
    }
    if maps.data.color.is_none() {
        source.warnings.insert(format!("{id} uses solid base color"));
    }
    maps.cook(source, finish, settings, id, base)
}

#[derive(Default)]
struct Mesh {
    positions: Vec<Vec3>,
    /// Empty until the first `v x y z r g b`. Then parallel to positions.
    colors: Vec<[u8; 3]>,
    uvs: Vec<Vec2>,
    normals: Vec<Vec3>,
    parts: Vec<String>,
    part_index: BTreeMap<String, usize>,
    materials: Vec<String>,
    material_index: BTreeMap<String, usize>,
    libraries: Vec<String>,
    /// Triangle corners by (part, material slot).
    faces: BTreeMap<(usize, usize), Vec<Corner>>,
    triangles: usize,
    /// Area-weighted polygon normals summed by (position, smoothing group).
    /// One contribution per face keeps the result independent of triangulation.
    smooth: HashMap<(u32, u32), Vec3>,
    skipped: BTreeSet<&'static str>,
    fanned: bool,
}
impl Mesh {
    fn parse(bytes: &[u8]) -> Result<Self> {
        let mut mesh = Mesh::default();
        let mut part = None;
        let mut slot = None;
        let mut smoothing = 0u32;
        let mut face = Vec::<Corner>::new();
        let mut points = Vec::<Vec3>::new();
        let mut order = Vec::<[usize; 3]>::new();
        statements(bytes, "OBJ", |key, rest| {
            match key {
                "v" => {
                    ensure!(mesh.positions.len() < MAX_ELEMENTS, "too many OBJ positions");
                    let count = rest.split_whitespace().count();
                    let v = numbers::<6>(rest, 3, 1.)?;
                    mesh.positions.push(Vec3::new(v[0], v[1], v[2]));
                    if count >= 6 {
                        mesh.colors.resize(mesh.positions.len() - 1, [255; 3]);
                    }
                    if count >= 6 || !mesh.colors.is_empty() {
                        mesh.colors.push(if count >= 6 {
                            [v[3], v[4], v[5]].map(|x| (x.clamp(0., 1.) * 255.).round() as u8)
                        } else {
                            [255; 3]
                        });
                    }
                }
                "vt" => {
                    ensure!(mesh.uvs.len() < MAX_ELEMENTS, "too many OBJ texture coordinates");
                    let [u, v] = numbers::<2>(rest, 1, 0.)?;
                    mesh.uvs.push(Vec2::new(u, v));
                }
                "vn" => {
                    ensure!(mesh.normals.len() < MAX_ELEMENTS, "too many OBJ normals");
                    mesh.normals.push(Vec3::from_array(numbers::<3>(rest, 3, 0.)?));
                }
                "o" | "g" => {
                    let id = name(rest);
                    let id = if id.is_empty() { "default".to_string() } else { id };
                    part = Some(match mesh.part_index.get(&id) {
                        Some(&i) => i,
                        None => {
                            ensure!(
                                mesh.parts.len() < MAX_NODES,
                                "more than {MAX_NODES} OBJ objects and groups"
                            );
                            mesh.part_index.insert(id.clone(), mesh.parts.len());
                            mesh.parts.push(id);
                            mesh.parts.len() - 1
                        }
                    });
                }
                "s" => {
                    smoothing = match rest {
                        "off" | "0" | "" => 0,
                        value => value
                            .parse::<u32>()
                            .ok()
                            .filter(|v| *v < FLAT)
                            .context("invalid smoothing group")?,
                    };
                }
                "usemtl" => {
                    let id = name(rest);
                    let id = if id.is_empty() { "default".to_string() } else { id };
                    slot = Some(match mesh.material_index.get(&id) {
                        Some(&i) => i,
                        None => {
                            ensure!(
                                mesh.materials.len() < MAX_MATERIALS,
                                "more than {MAX_MATERIALS} OBJ materials"
                            );
                            mesh.material_index.insert(id.clone(), mesh.materials.len());
                            mesh.materials.push(id);
                            mesh.materials.len() - 1
                        }
                    });
                }
                "mtllib" => {
                    ensure!(
                        mesh.libraries.len() < MAX_LIBRARIES && rest.len() <= MAX_LIBRARIES * 256,
                        "too many or overlong material library references"
                    );
                    if !rest.is_empty() {
                        mesh.libraries.push(rest.to_string());
                    }
                }
                "f" => {
                    face.clear();
                    for token in rest.split_whitespace() {
                        ensure!(
                            face.len() < MAX_CORNERS,
                            "a face has more than {MAX_CORNERS} corners"
                        );
                        let mut fields = token.split('/');
                        let v = index(fields.next().unwrap_or(""), mesh.positions.len())?;
                        let mut optional = |count: usize| -> Result<u32> {
                            match fields.next() {
                                None | Some("") => Ok(NONE),
                                Some(text) => index(text, count),
                            }
                        };
                        let t = optional(mesh.uvs.len())?;
                        let n = optional(mesh.normals.len())?;
                        ensure!(fields.next().is_none(), "a face corner has more than three indices");
                        face.push(Corner { v, t, n, tag: 0 });
                    }
                    ensure!(face.len() >= 3, "a face needs at least three corners");
                    ensure!(
                        face.len() - 2 <= MAX_TRIANGLES - mesh.triangles,
                        "OBJ exceeds {MAX_TRIANGLES} triangles"
                    );
                    points.clear();
                    points.extend(face.iter().map(|c| mesh.positions[c.v as usize]));
                    mesh.fanned |= !triangulate(&points, &mut order);
                    if smoothing != 0 && face.iter().any(|c| c.n == NONE) {
                        let mut normal = Vec3::ZERO;
                        for (i, &a) in points.iter().enumerate() {
                            let b = points[(i + 1) % points.len()];
                            normal += Vec3::new(
                                (a.y - b.y) * (a.z + b.z),
                                (a.z - b.z) * (a.x + b.x),
                                (a.x - b.x) * (a.y + b.y),
                            );
                        }
                        for c in face.iter().filter(|c| c.n == NONE) {
                            *mesh.smooth.entry((c.v, smoothing)).or_default() += normal;
                        }
                    }
                    let part = match part {
                        Some(i) => i,
                        None => {
                            mesh.part_index.insert("default".into(), mesh.parts.len());
                            mesh.parts.push("default".into());
                            *part.insert(mesh.parts.len() - 1)
                        }
                    };
                    let slot = match slot {
                        Some(i) => i,
                        None => {
                            mesh.material_index
                                .insert("default".into(), mesh.materials.len());
                            mesh.materials.push("default".into());
                            *slot.insert(mesh.materials.len() - 1)
                        }
                    };
                    let list = mesh.faces.entry((part, slot)).or_default();
                    for tri in &order {
                        let tag = if smoothing == 0 {
                            FLAT | (mesh.triangles as u32)
                        } else {
                            smoothing
                        };
                        list.extend(tri.map(|k| {
                            let mut c = face[k];
                            if c.n == NONE {
                                c.tag = tag;
                            }
                            c
                        }));
                        mesh.triangles += 1;
                    }
                }
                "l" => {
                    mesh.skipped.insert("Line");
                }
                "p" => {
                    mesh.skipped.insert("Point");
                }
                "curv" | "curv2" | "surf" | "cstype" | "vp" => {
                    mesh.skipped.insert("Free-form curve and surface");
                }
                _ => {}
            }
            Ok(())
        })?;
        Ok(mesh)
    }
}

impl Source {
    pub(super) fn read_obj(&mut self, files: &Files, file: &str, settings: &Value) -> Result<()> {
        let mesh = Mesh::parse(&files[file])?;
        for kind in &mesh.skipped {
            self.warnings
                .insert(format!("{kind} elements omitted from the OBJ."));
        }
        if mesh.fanned {
            self.warnings.insert(format!(
                "Faces above {MAX_EAR_CORNERS} corners use fan triangulation. Triangulate concave polygons before export."
            ));
        }
        let mut library_data = BTreeMap::new();
        // Each library is read once, and at most MAX_LIBRARIES of them, however
        // many names the statements list or repeat.
        let mut names = Vec::new();
        let mut members = BTreeSet::new();
        for reference in &mesh.libraries {
            // A filename may contain spaces. Otherwise the statement lists several.
            let listed = if lookup(files, file, reference).is_some() {
                vec![reference.as_str()]
            } else {
                reference.split_whitespace().collect()
            };
            for name in listed {
                if names.contains(&name) {
                    continue;
                }
                ensure!(
                    names.len() < MAX_LIBRARIES,
                    "the OBJ names more than {MAX_LIBRARIES} material libraries"
                );
                names.push(name);
            }
        }
        for name in names {
            let Some(bytes) = lookup(files, file, name) else {
                self.warnings.insert(format!(
                    "Material library {} is missing from the archive. Import a ZIP with the MTL and its textures.",
                    short(name)
                ));
                continue;
            };
            // Two spellings can resolve to the same archive member.
            if !members.insert(bytes.as_ptr()) {
                continue;
            }
            let parent = FilePath::new(file).parent().unwrap_or(FilePath::new(""));
            let path = parent.join(name.replace('\\', "/"));
            let path = path.to_str().unwrap_or(file).to_string();
            library(bytes, &path, &mut library_data, &mut self.warnings)?;
        }
        let used = mesh
            .faces
            .keys()
            .map(|k| k.0)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .enumerate()
            .map(|(order, part)| (part, order))
            .collect::<BTreeMap<_, _>>();
        let multiple = mesh.materials.len() > 1;
        let mut finishes: BTreeMap<_, Finish> = BTreeMap::new();
        let mut nodes = BTreeMap::new();
        let mut missing_uv = false;
        for (&(part, slot), corners) in &mesh.faces {
            let label = &mesh.parts[part];
            if !include_node(settings, label, used[&part]) {
                continue;
            }
            let id = &mesh.materials[slot];
            let finish = match finishes.get(&slot) {
                Some(finish) => finish.clone(),
                None => {
                    let mtl = library_data.get(id);
                    if mtl.is_none() && id != "default" && !mesh.libraries.is_empty() {
                        self.warnings.insert(format!(
                            "Material {} is not defined by a linked MTL library.",
                            short(id)
                        ));
                    }
                    let finish = material(self, id, mtl, multiple, files, file, settings)?;
                    finishes.insert(slot, finish.clone());
                    finish
                }
            };
            let transform = library_data
                .get(id)
                .and_then(|(m, _)| m.maps.get("color"))
                .map(|l| (Vec2::from_array(l.scale), Vec2::from_array(l.offset)))
                .filter(|&(s, o)| s != Vec2::ONE || o != Vec2::ZERO);
            ensure!(
                corners.len() / 3 <= MAX_TRIANGLES - self.triangles,
                "expanded geometry exceeds import capacity"
            );
            let mut remap = HashMap::<Corner, u32>::new();
            let mut vertices = Vec::new();
            let mut indices = Vec::with_capacity(corners.len());
            for tri in corners.chunks_exact(3) {
                let [a, b, c] = [tri[0], tri[1], tri[2]].map(|c| mesh.positions[c.v as usize]);
                let facet = (b - a).cross(c - a);
                for &corner in tri {
                    if let Some(&k) = remap.get(&corner) {
                        indices.push(k);
                        continue;
                    }
                    ensure!(
                        vertices.len() < MAX_VERTICES - self.vertices,
                        "too many input vertices"
                    );
                    let normal = if corner.n != NONE {
                        mesh.normals[corner.n as usize]
                    } else if corner.tag & FLAT != 0 {
                        facet
                    } else {
                        mesh.smooth.get(&(corner.v, corner.tag)).copied().unwrap_or(facet)
                    };
                    let uv = if corner.t == NONE {
                        missing_uv |= finish.texture.is_some() || finish.emissive_map.is_some();
                        Vec2::ZERO
                    } else {
                        let mut uv = mesh.uvs[corner.t as usize];
                        if let Some((scale, offset)) = transform {
                            uv = uv * scale + offset;
                        }
                        // The cooked convention has V increasing downwards.
                        Vec2::new(uv.x, 1. - uv.y)
                    };
                    let mut vertex =
                        ModelVertex::new(mesh.positions[corner.v as usize], normal, uv);
                    if let Some(&[r, g, b]) = mesh.colors.get(corner.v as usize) {
                        vertex.color = [r, g, b, 255];
                    }
                    let k = vertices.len() as u32;
                    remap.insert(corner, k);
                    indices.push(k);
                    vertices.push(vertex);
                }
            }
            let node = match nodes.get(&part) {
                Some(&node) => node,
                None => {
                    let node = self.rig.nodes.len();
                    self.rig.nodes.push(Node {
                        name: label.clone(),
                        ..Default::default()
                    });
                    nodes.insert(part, node);
                    node
                }
            };
            self.add(RawPiece {
                tress: None,
                vertices,
                targets: vec![],
                indices,
                node: Some(node),
                skin: None,
                material: finish,
                material_name: (!id.is_empty() && id != "default").then(|| id.clone()),
            })?;
        }
        if missing_uv {
            self.warnings.insert(
                "Textured OBJ faces without vt coordinates sample the texture origin.".into(),
            );
        }
        Ok(())
    }
}
