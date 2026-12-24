//! Agent-native visual and quantitative topographic inspection for Partitioned
//! 3D Mesh Terrain.
//!
//! Provides:
//! - Deterministic top-down topographic and heatmap PNG rendering ([`render_topo_png`])
//!   with Lambertian directional hillshade, horizon sky occlusion, elevation
//!   contours, hydrology, semantic region outlines, caves, arches, roads, rivers,
//!   and gameplay violation markers.
//! - Cross-section elevation profiles and 3D terrain + volumetric line-of-sight
//!   checks ([`sample_profile`]).
//! - Automated gameplay invariant auditing ([`audit_terrain`]) across semantic
//!   regions, build pads, lakes, road grades, river monotonicity, cave vertical
//!   headroom, landmark sightlines, and world slope distributions.

use crate::field::{TerrainField, region_signed_distance};
use crate::schema::{
    LakeModifier, PadModifier, RegionShape, RiverSource, TerrainModifier, TerrainSpec,
};
use crate::volume::{CompiledVolumeModifiers, raycast_column};
use anyhow::{Result, ensure};
use glam::{Vec2, Vec3};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

/// Default output edge length (in pixels) for [`render_topo_png`].
pub const DEFAULT_TOPO_SIZE: u32 = 512;
/// Minimum clamped edge length (in pixels) for [`render_topo_png`].
pub const MIN_TOPO_SIZE: u32 = 128;
/// Maximum clamped edge length (in pixels) for [`render_topo_png`].
pub const MAX_TOPO_SIZE: u32 = 4096;
/// Default eye height (in metres above ground) for [`SightlineQuery`].
pub const DEFAULT_EYE_HEIGHT_M: f32 = 1.7;
/// Default minimum floor-to-ceiling vertical headroom in caves (in metres).
pub const DEFAULT_MIN_CAVE_HEADROOM_M: f32 = 2.2;
/// Maximum allowed interior slope (in degrees) for a flat build [`PadModifier`].
pub const MAX_PAD_SLOPE_DEG: f32 = 3.0;
/// Minimum required vertical clearance (in metres) for a pad near/overlapping a lake.
pub const MIN_PAD_FLOOD_CLEARANCE_M: f32 = 0.25;
/// Allowed tolerance over `max_grade` when auditing road steepness.
pub const ROAD_GRADE_TOLERANCE: f32 = 0.005;

fn default_eye_height() -> f32 {
    DEFAULT_EYE_HEIGHT_M
}

/// Visualization mode for [`render_topo_png`].
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum TopoMode {
    #[default]
    Composite,
    Relief,
    Slope,
    Flow,
    Wear,
    Sediment,
    Talus,
    Wetness,
    SkyOcclusion,
}

/// Vector polylines and violation coordinates drawn over topographic renders.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TopoOverlay {
    #[serde(default)]
    pub road_paths: Vec<Vec<[f32; 2]>>,
    #[serde(default)]
    pub river_paths: Vec<Vec<[f32; 2]>>,
    #[serde(default)]
    pub violation_points: Vec<[f32; 2]>,
}

/// Named 2D-endpoint landmark sightline query evaluated at `ground(p) + eye_height`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SightlineQuery {
    pub name: String,
    pub from: [f32; 2],
    pub to: [f32; 2],
    #[serde(default = "default_eye_height")]
    pub eye_height: f32,
}

/// Cross-section elevation profile and 3D sightline occlusion report.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileReport {
    pub name: String,
    pub from: [f32; 2],
    pub to: [f32; 2],
    pub length_m: f32,
    pub min_y: f32,
    pub max_y: f32,
    pub max_grade: f32,
    pub mean_grade: f32,
    pub sightline_clear: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_at: Option<[f32; 3]>,
    pub samples: Vec<[f32; 3]>,
}

/// Decoupled upstream constraint and query inputs for [`audit_terrain`].
#[derive(Clone, Debug)]
pub struct AuditInput<'a> {
    /// `(road_id, observed_max_grade, max_grade_limit, centerline_xz)`.
    pub road_checks: &'a [(String, f32, f32, Vec<[f32; 2]>)],
    /// `(river_id, is_monotonic)`.
    pub river_monotonic: &'a [(String, bool)],
    /// Landmark sightlines to verify against the terrain field and 3D volume.
    pub sightlines: &'a [SightlineQuery],
    /// Minimum required vertical headroom inside caves (metres; defaults to `2.2` if `<= 0`).
    pub min_cave_headroom_m: f32,
}

impl Default for AuditInput<'_> {
    fn default() -> Self {
        Self {
            road_checks: &[],
            river_monotonic: &[],
            sightlines: &[],
            min_cave_headroom_m: DEFAULT_MIN_CAVE_HEADROOM_M,
        }
    }
}

/// Severity classification of an [`AuditIssue`].
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum AuditSeverity {
    Error,
    Warning,
}

/// Actionable gameplay invariant violation discovered by [`audit_terrain`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AuditIssue {
    pub severity: AuditSeverity,
    pub category: String,
    pub target: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<[f32; 3]>,
}

/// Quantitative elevation and slope summary for a semantic region or build pad.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RegionStats {
    pub id: String,
    /// `"region"` for a [`crate::schema::SemanticRegion`] or `"pad"` for a [`PadModifier`].
    pub kind: String,
    pub sample_count: usize,
    pub min_y: f32,
    pub max_y: f32,
    pub mean_y: f32,
    pub mean_slope_deg: f32,
    pub max_slope_deg: f32,
}

/// Percentage distribution of terrain slopes across standard gameplay slope bands.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SlopeHistogram {
    pub flat_0_15: f32,
    pub gentle_15_30: f32,
    pub steep_30_45: f32,
    pub cliff_45_plus: f32,
}

/// Vertical floor-to-ceiling clearance report for one [`crate::schema::CaveModifier`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CaveClearanceCheck {
    pub id: String,
    pub ok: bool,
    pub stations_checked: usize,
    pub min_headroom_m: f32,
    pub required_headroom_m: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worst_location: Option<[f32; 3]>,
}

/// Full quantitative gameplay audit produced by [`audit_terrain`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TerrainAudit {
    pub ok: bool,
    pub issues: Vec<AuditIssue>,
    pub region_stats: Vec<RegionStats>,
    pub elevation_range: [f32; 2],
    pub slope_histogram: SlopeHistogram,
    pub cave_checks: Vec<CaveClearanceCheck>,
    pub sightline_checks: Vec<ProfileReport>,
}

impl TerrainAudit {
    /// Extract `[x, z]` coordinates of all located issues for [`TopoOverlay::violation_points`].
    pub fn violation_points(&self) -> Vec<[f32; 2]> {
        self.issues
            .iter()
            .filter_map(|issue| issue.location.map(|p| [p[0], p[2]]))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Topographic map visualization
// ---------------------------------------------------------------------------

/// Render a deterministic top-down topographic or physical-mask visualization of
/// `field` and encode it as PNG bytes.
///
/// `size` defaults to `512` when `0` and is clamped to `128..=4096`.
pub fn render_topo_png(
    spec: &TerrainSpec,
    field: &TerrainField,
    mode: TopoMode,
    size: u32,
    contour_interval: f32,
    overlay: &TopoOverlay,
) -> Result<Vec<u8>> {
    ensure!(!field.is_empty(), "cannot render topographic map of empty terrain field");

    let edge = if size == 0 {
        DEFAULT_TOPO_SIZE
    } else {
        size.clamp(MIN_TOPO_SIZE, MAX_TOPO_SIZE)
    };
    let w = edge as usize;
    let h = edge as usize;

    let mat_linear = resolve_material_linear_colors(spec);
    let lakes = collect_lake_shapes(spec);
    let has_sky_occ = field.sky_occlusion.iter().any(|&v| v > 1e-4);

    let pixels = match mode {
        TopoMode::Composite => {
            render_composite_sheet(
                spec,
                field,
                edge,
                contour_interval,
                overlay,
                &mat_linear,
                &lakes,
                has_sky_occ,
            )
        }
        TopoMode::Relief => render_relief_panel(
            spec,
            field,
            w,
            h,
            contour_interval,
            overlay,
            &mat_linear,
            &lakes,
            has_sky_occ,
        ),
        TopoMode::Slope => render_heatmap_panel(field, w, h, HeatmapChannel::Slope),
        TopoMode::Flow => render_heatmap_panel(field, w, h, HeatmapChannel::Flow),
        TopoMode::Wear => render_heatmap_panel(field, w, h, HeatmapChannel::Wear),
        TopoMode::Sediment => render_heatmap_panel(field, w, h, HeatmapChannel::Sediment),
        TopoMode::Talus => render_heatmap_panel(field, w, h, HeatmapChannel::Talus),
        TopoMode::Wetness => render_heatmap_panel(field, w, h, HeatmapChannel::Wetness),
        TopoMode::SkyOcclusion => render_heatmap_panel(field, w, h, HeatmapChannel::SkyOcclusion),
    };

    engine::interface_layer::png(edge, edge, pixels.into_iter())
}

#[derive(Clone, Copy)]
enum HeatmapChannel {
    Slope,
    Flow,
    Wear,
    Sediment,
    Talus,
    Wetness,
    SkyOcclusion,
}

struct ResolvedLake<'a> {
    shape: &'a RegionShape,
    water_y: f32,
    depth: f32,
}

fn collect_lake_shapes(spec: &TerrainSpec) -> Vec<ResolvedLake<'_>> {
    let mut out = Vec::new();
    for m in &spec.modifiers {
        if let TerrainModifier::Lake(lake) = m
            && let Some(shape) = resolve_lake_shape(spec, lake)
        {
            out.push(ResolvedLake {
                shape,
                water_y: lake.water_y,
                depth: lake.depth.max(0.25),
            });
        }
    }
    out
}

fn resolve_material_linear_colors(spec: &TerrainSpec) -> Vec<[f32; 3]> {
    if spec.materials.is_empty() {
        return vec![[0.25, 0.30, 0.20]];
    }
    spec.materials
        .iter()
        .map(|m| world::visual::parse_hex_color(&m.color).unwrap_or([0.32, 0.32, 0.30]))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn render_composite_sheet(
    spec: &TerrainSpec,
    field: &TerrainField,
    size: u32,
    contour_interval: f32,
    overlay: &TopoOverlay,
    mat_linear: &[[f32; 3]],
    lakes: &[ResolvedLake<'_>],
    has_sky_occ: bool,
) -> Vec<[u8; 4]> {
    let s = size as usize;
    let mid = s / 2;
    let w_left = mid - 1;
    let w_right = s - (mid + 1);
    let h_top = mid - 1;
    let h_bottom = s - (mid + 1);

    let tl = render_relief_panel(
        spec,
        field,
        w_left,
        h_top,
        contour_interval,
        overlay,
        mat_linear,
        lakes,
        has_sky_occ,
    );
    let tr = render_heatmap_panel(field, w_right, h_top, HeatmapChannel::Slope);
    let bl = render_hydrology_panel(spec, field, w_left, h_bottom, overlay, lakes);
    let br = render_erosion_rgb_panel(field, w_right, h_bottom);

    let divider = [16u8, 18, 22, 255];
    let mut out = vec![divider; s * s];

    blit_panel(&mut out, s, 0, 0, &tl, w_left, h_top);
    blit_panel(&mut out, s, mid + 1, 0, &tr, w_right, h_top);
    blit_panel(&mut out, s, 0, mid + 1, &bl, w_left, h_bottom);
    blit_panel(&mut out, s, mid + 1, mid + 1, &br, w_right, h_bottom);
    out
}

fn blit_panel(
    dst: &mut [[u8; 4]],
    dst_w: usize,
    ox: usize,
    oy: usize,
    src: &[[u8; 4]],
    src_w: usize,
    src_h: usize,
) {
    for y in 0..src_h {
        let d_off = (oy + y) * dst_w + ox;
        let s_off = y * src_w;
        dst[d_off..d_off + src_w].copy_from_slice(&src[s_off..s_off + src_w]);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_relief_panel(
    spec: &TerrainSpec,
    field: &TerrainField,
    w: usize,
    h: usize,
    contour_interval: f32,
    overlay: &TopoOverlay,
    mat_linear: &[[f32; 3]],
    lakes: &[ResolvedLake<'_>],
    has_sky_occ: bool,
) -> Vec<[u8; 4]> {
    let sun = Vec3::new(0.55, 0.72, 0.42).normalize();
    let bounds = field.bounds;
    let span_x = bounds.width();
    let span_z = bounds.depth();
    let mat_count = field.material_count.max(1);
    let mut w_buf = vec![0.0f32; mat_count];

    let mut pixels = vec![[0u8, 0, 0, 255]; w * h];
    let mut heights_px = vec![0.0f32; w * h];

    for py in 0..h {
        let wz = bounds.min[1] + ((py as f32 + 0.5) / h as f32) * span_z;
        let row_off = py * w;
        for px in 0..w {
            let wx = bounds.min[0] + ((px as f32 + 0.5) / w as f32) * span_x;
            let elev = field.sample_height(wx, wz);
            heights_px[row_off + px] = elev;

            let n = Vec3::from_array(field.sample_normal(wx, wz));
            let masks = field.sample_masks(wx, wz);
            field.sample_weights(wx, wz, &mut w_buf);

            let mut lin = [0.0f32; 3];
            for (i, &weight) in w_buf.iter().enumerate() {
                if weight <= 0.0 {
                    continue;
                }
                let c = mat_linear
                    .get(i)
                    .copied()
                    .unwrap_or_else(|| mat_linear[0]);
                lin[0] += weight * c[0];
                lin[1] += weight * c[1];
                lin[2] += weight * c[2];
            }

            let ndotl = n.dot(sun).clamp(0.0, 1.0);
            let ao = if has_sky_occ {
                masks.sky_occlusion.clamp(0.0, 1.0)
            } else {
                1.0
            };
            let shade = (0.24 + 0.86 * ndotl) * (0.35 + 0.65 * ao);

            let mut rgb = [
                lin_to_srgb_u8(lin[0] * shade),
                lin_to_srgb_u8(lin[1] * shade),
                lin_to_srgb_u8(lin[2] * shade),
                255,
            ];

            // Lake water tint where elevation sits at or below the water plane.
            for lake in lakes {
                if elev <= lake.water_y + 0.05
                    && region_signed_distance(lake.shape, wx, wz) <= 0.0
                {
                    let depth_t = ((lake.water_y - elev).max(0.0) / lake.depth).clamp(0.0, 1.0);
                    let water_rgb = lerp_rgb([68, 162, 224], [22, 82, 166], depth_t);
                    rgb = blend_rgba(rgb, [water_rgb[0], water_rgb[1], water_rgb[2], 215]);
                    break;
                }
            }

            // Highlight concentrated hydrological flow channels (`flow > 0.55`) with a smooth ramp.
            if masks.flow > 0.55 {
                let t = ((masks.flow - 0.55) / 0.45).clamp(0.0, 1.0);
                let flow_rgb = lerp_rgb([36, 128, 220], [114, 218, 255], t);
                let alpha = (232.0 * t.powf(1.25)).round().clamp(0.0, 232.0) as u8;
                rgb = blend_rgba(rgb, [flow_rgb[0], flow_rgb[1], flow_rgb[2], alpha]);
            }

            pixels[row_off + px] = rgb;
        }
    }

    // Elevation contour lines (minor every `contour_interval`, bold index every `5 * contour_interval`).
    if contour_interval.is_finite() && contour_interval > 1e-4 {
        let index_interval = contour_interval * 5.0;
        let minor_color = [32u8, 26, 22, 118];
        let index_color = [18u8, 14, 12, 224];

        for py in 0..h {
            let row_off = py * w;
            for px in 0..w {
                let h0 = heights_px[row_off + px];
                let b0 = (h0 / contour_interval).floor() as i64;
                let ib0 = (h0 / index_interval).floor() as i64;

                let mut is_index = false;
                let mut is_minor = false;

                if px + 1 < w {
                    let hr = heights_px[row_off + px + 1];
                    if (hr / index_interval).floor() as i64 != ib0 {
                        is_index = true;
                    } else if (hr / contour_interval).floor() as i64 != b0 {
                        is_minor = true;
                    }
                }
                if !is_index && py + 1 < h {
                    let hd = heights_px[(py + 1) * w + px];
                    if (hd / index_interval).floor() as i64 != ib0 {
                        is_index = true;
                    } else if (hd / contour_interval).floor() as i64 != b0 {
                        is_minor = true;
                    }
                }

                if is_index {
                    pixels[row_off + px] = blend_rgba(pixels[row_off + px], index_color);
                } else if is_minor {
                    pixels[row_off + px] = blend_rgba(pixels[row_off + px], minor_color);
                }
            }
        }
    }

    // River polylines (solved paths from overlay, or fallback to declared river splines).
    let river_color = [42u8, 160, 252, 235];
    let river_halo = [16u8, 48, 92, 165];
    let river_w = (w as f32 / 256.0).clamp(1.25, 2.5);
    if !overlay.river_paths.is_empty() {
        for path in &overlay.river_paths {
            let pts = world_poly_to_px(bounds, w, h, path);
            draw_polyline(&mut pixels, w, h, &pts, river_w + 1.2, river_halo);
            draw_polyline(&mut pixels, w, h, &pts, river_w, river_color);
        }
    } else {
        for m in &spec.modifiers {
            if let TerrainModifier::River(r) = m
                && let RiverSource::Spline { points } = &r.source
            {
                let pts = world_poly_to_px(bounds, w, h, points);
                draw_polyline(&mut pixels, w, h, &pts, river_w + 1.2, river_halo);
                draw_polyline(&mut pixels, w, h, &pts, river_w, river_color);
            }
        }
    }

    // Semantic region borders (`Circle`, `Rect`, `Polygon`) in crisp cyan/white.
    let reg_halo = [14u8, 36, 44, 175];
    let reg_color = [208u8, 250, 255, 235];
    let reg_w = (w as f32 / 320.0).clamp(1.1, 2.0);
    for region in &spec.regions {
        let outline = region_outline_px(bounds, w, h, &region.shape);
        if outline.len() >= 2 {
            draw_closed_polyline(&mut pixels, w, h, &outline, reg_w + 1.0, reg_halo);
            draw_closed_polyline(&mut pixels, w, h, &outline, reg_w, reg_color);
        }
    }

    // Road polylines in amber/gold.
    let road_halo = [48u8, 32, 10, 190];
    let road_color = [248u8, 194, 52, 245];
    let road_w = (w as f32 / 240.0).clamp(1.4, 2.8);
    for path in &overlay.road_paths {
        let pts = world_poly_to_px(bounds, w, h, path);
        draw_polyline(&mut pixels, w, h, &pts, road_w + 1.4, road_halo);
        draw_polyline(&mut pixels, w, h, &pts, road_w, road_color);
    }

    // Volumetric modifiers: dashed magenta caves & cyan arch spans.
    let cave_halo = [44u8, 10, 42, 185];
    let cave_color = [248u8, 66, 224, 245];
    let arch_halo = [10u8, 42, 52, 190];
    let arch_color = [52u8, 238, 248, 245];
    let vol_w = (w as f32 / 240.0).clamp(1.5, 2.8);
    let dash_on = (w as f32 / 48.0).clamp(4.0, 9.0);
    let dash_off = (w as f32 / 72.0).clamp(3.0, 6.0);

    for m in &spec.modifiers {
        match m {
            TerrainModifier::Cave(cave) if cave.points.len() >= 2 => {
                let pts: Vec<Vec2> = cave
                    .points
                    .iter()
                    .map(|p| world_to_px(bounds, w, h, [p[0], p[2]]))
                    .collect();
                draw_dashed_polyline(
                    &mut pixels,
                    w,
                    h,
                    &pts,
                    vol_w + 1.2,
                    dash_on,
                    dash_off,
                    cave_halo,
                );
                draw_dashed_polyline(
                    &mut pixels,
                    w,
                    h,
                    &pts,
                    vol_w,
                    dash_on,
                    dash_off,
                    cave_color,
                );
            }
            TerrainModifier::Arch(arch) => {
                let p0 = world_to_px(bounds, w, h, [arch.start[0], arch.start[2]]);
                let p1 = world_to_px(bounds, w, h, [arch.end[0], arch.end[2]]);
                draw_segment(&mut pixels, w, h, p0, p1, vol_w + 1.4, arch_halo);
                draw_segment(&mut pixels, w, h, p0, p1, vol_w, arch_color);
                draw_disc(&mut pixels, w, h, p0, vol_w * 1.15, arch_color);
                draw_disc(&mut pixels, w, h, p1, vol_w * 1.15, arch_color);
            }
            _ => {}
        }
    }

    // Gameplay audit violation markers (bright red crosshairs + rings).
    let marker_r = (w as f32 / 46.0).clamp(4.5, 8.5);
    for &vp in &overlay.violation_points {
        let p = world_to_px(bounds, w, h, vp);
        draw_violation_marker(&mut pixels, w, h, p, marker_r);
    }

    pixels
}

fn render_heatmap_panel(
    field: &TerrainField,
    w: usize,
    h: usize,
    channel: HeatmapChannel,
) -> Vec<[u8; 4]> {
    let bounds = field.bounds;
    let span_x = bounds.width();
    let span_z = bounds.depth();
    let mut pixels = vec![[0u8, 0, 0, 255]; w * h];

    for py in 0..h {
        let wz = bounds.min[1] + ((py as f32 + 0.5) / h as f32) * span_z;
        let row_off = py * w;
        for px in 0..w {
            let wx = bounds.min[0] + ((px as f32 + 0.5) / w as f32) * span_x;
            let rgb = match channel {
                HeatmapChannel::Slope => ramp_slope(field.sample_slope_deg(wx, wz)),
                HeatmapChannel::Flow => ramp_flow(field.sample_masks(wx, wz).flow),
                HeatmapChannel::Wetness => ramp_wetness(field.sample_masks(wx, wz).wetness),
                HeatmapChannel::Wear => ramp_wear(field.sample_masks(wx, wz).wear),
                HeatmapChannel::Sediment => ramp_sediment(field.sample_masks(wx, wz).sediment),
                HeatmapChannel::Talus => ramp_talus(field.sample_masks(wx, wz).talus),
                HeatmapChannel::SkyOcclusion => {
                    ramp_sky_occlusion(field.sample_masks(wx, wz).sky_occlusion)
                }
            };
            pixels[row_off + px] = [rgb[0], rgb[1], rgb[2], 255];
        }
    }
    pixels
}

fn render_hydrology_panel(
    spec: &TerrainSpec,
    field: &TerrainField,
    w: usize,
    h: usize,
    overlay: &TopoOverlay,
    lakes: &[ResolvedLake<'_>],
) -> Vec<[u8; 4]> {
    let bounds = field.bounds;
    let span_x = bounds.width();
    let span_z = bounds.depth();
    let sun = Vec3::new(0.55, 0.72, 0.42).normalize();
    let mut pixels = vec![[0u8, 0, 0, 255]; w * h];

    for py in 0..h {
        let wz = bounds.min[1] + ((py as f32 + 0.5) / h as f32) * span_z;
        let row_off = py * w;
        for px in 0..w {
            let wx = bounds.min[0] + ((px as f32 + 0.5) / w as f32) * span_x;
            let elev = field.sample_height(wx, wz);
            let masks = field.sample_masks(wx, wz);
            let ndotl = Vec3::from_array(field.sample_normal(wx, wz))
                .dot(sun)
                .clamp(0.0, 1.0);

            let wet_rgb = ramp_wetness(masks.wetness);
            let flow_rgb = ramp_flow(masks.flow);
            let flow_mix = (masks.flow * 1.15).clamp(0.0, 1.0);
            let mut rgb = lerp_rgb(wet_rgb, flow_rgb, flow_mix);

            // Subtle relief cue keeps ridges legible in dry zones.
            let hill = 0.80 + 0.28 * ndotl;
            rgb = [
                (rgb[0] as f32 * hill).round().clamp(0.0, 255.0) as u8,
                (rgb[1] as f32 * hill).round().clamp(0.0, 255.0) as u8,
                (rgb[2] as f32 * hill).round().clamp(0.0, 255.0) as u8,
            ];

            let mut px_rgba = [rgb[0], rgb[1], rgb[2], 255];
            for lake in lakes {
                if elev <= lake.water_y + 0.05
                    && region_signed_distance(lake.shape, wx, wz) <= 0.0
                {
                    px_rgba = blend_rgba(px_rgba, [56, 178, 250, 180]);
                    break;
                }
            }
            pixels[row_off + px] = px_rgba;
        }
    }

    let river_w = (w as f32 / 220.0).clamp(1.2, 2.2);
    if !overlay.river_paths.is_empty() {
        for path in &overlay.river_paths {
            let pts = world_poly_to_px(bounds, w, h, path);
            draw_polyline(&mut pixels, w, h, &pts, river_w, [196, 246, 255, 240]);
        }
    } else {
        for m in &spec.modifiers {
            if let TerrainModifier::River(r) = m
                && let RiverSource::Spline { points } = &r.source
            {
                let pts = world_poly_to_px(bounds, w, h, points);
                draw_polyline(&mut pixels, w, h, &pts, river_w, [196, 246, 255, 240]);
            }
        }
    }
    pixels
}

fn render_erosion_rgb_panel(field: &TerrainField, w: usize, h: usize) -> Vec<[u8; 4]> {
    let bounds = field.bounds;
    let span_x = bounds.width();
    let span_z = bounds.depth();
    let sun = Vec3::new(0.55, 0.72, 0.42).normalize();
    let mut pixels = vec![[0u8, 0, 0, 255]; w * h];

    for py in 0..h {
        let wz = bounds.min[1] + ((py as f32 + 0.5) / h as f32) * span_z;
        let row_off = py * w;
        for px in 0..w {
            let wx = bounds.min[0] + ((px as f32 + 0.5) / w as f32) * span_x;
            let masks = field.sample_masks(wx, wz);
            let ndotl = Vec3::from_array(field.sample_normal(wx, wz))
                .dot(sun)
                .clamp(0.0, 1.0);

            let base = 16.0 + 26.0 * ndotl;
            let wear = masks.wear.clamp(0.0, 1.0);
            let sed = masks.sediment.clamp(0.0, 1.0);
            let talus = masks.talus.clamp(0.0, 1.0);

            // Red = hydraulic wear, Blue = alluvial sediment, Amber = thermal talus.
            let r = (base + wear * 232.0 + talus * 228.0 + sed * 28.0).clamp(0.0, 255.0);
            let g = (base + wear * 44.0 + talus * 164.0 + sed * 116.0).clamp(0.0, 255.0);
            let b = (base + wear * 36.0 + talus * 32.0 + sed * 238.0).clamp(0.0, 255.0);
            pixels[row_off + px] = [r.round() as u8, g.round() as u8, b.round() as u8, 255];
        }
    }
    pixels
}

// ---------------------------------------------------------------------------
// Perceptual color ramps
// ---------------------------------------------------------------------------

fn ramp_multi(stops: &[(f32, [u8; 3])], t: f32) -> [u8; 3] {
    let x = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if x <= t1 {
            let u = if (t1 - t0).abs() > 1e-6 {
                ((x - t0) / (t1 - t0)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return lerp_rgb(c0, c1, u);
        }
    }
    stops.last().map_or([0, 0, 0], |&(_, c)| c)
}

fn ramp_slope(slope_deg: f32) -> [u8; 3] {
    // 0..60 deg: green -> yellow -> orange -> vivid red above 35 deg cliff threshold.
    const STOPS: [(f32, [u8; 3]); 6] = [
        (0.0, [34, 136, 62]),      // 0 deg
        (0.25, [132, 198, 58]),    // 15 deg
        (0.50, [246, 206, 48]),    // 30 deg
        (0.583, [242, 108, 32]),   // 35 deg cliff transition
        (0.75, [224, 34, 34]),     // 45 deg cliff
        (1.0, [255, 28, 96]),      // 60+ deg sheer
    ];
    ramp_multi(&STOPS, (slope_deg / 60.0).clamp(0.0, 1.0))
}

fn ramp_flow(v: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 5] = [
        (0.0, [10, 18, 42]),
        (0.30, [18, 68, 158]),
        (0.60, [32, 158, 226]),
        (0.85, [92, 232, 250]),
        (1.0, [244, 252, 255]),
    ];
    ramp_multi(&STOPS, v)
}

fn ramp_wetness(v: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [14, 22, 38]),
        (0.40, [22, 104, 134]),
        (0.78, [68, 214, 208]),
        (1.0, [232, 255, 250]),
    ];
    ramp_multi(&STOPS, v)
}

fn ramp_wear(v: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [20, 24, 34]),
        (0.35, [156, 54, 36]),
        (0.75, [246, 166, 44]),
        (1.0, [255, 248, 232]),
    ];
    ramp_multi(&STOPS, v)
}

fn ramp_sediment(v: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [20, 26, 36]),
        (0.35, [148, 114, 58]),
        (0.75, [242, 204, 96]),
        (1.0, [255, 250, 236]),
    ];
    ramp_multi(&STOPS, v)
}

fn ramp_talus(v: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [22, 24, 32]),
        (0.38, [186, 102, 42]),
        (0.76, [248, 188, 66]),
        (1.0, [255, 248, 236]),
    ];
    ramp_multi(&STOPS, v)
}

fn ramp_sky_occlusion(v: f32) -> [u8; 3] {
    const STOPS: [(f32, [u8; 3]); 4] = [
        (0.0, [16, 14, 36]),
        (0.45, [54, 98, 156]),
        (0.80, [148, 206, 242]),
        (1.0, [242, 248, 255]),
    ];
    ramp_multi(&STOPS, v)
}

#[inline]
fn lin_to_srgb_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0).sqrt() * 255.0).round().clamp(0.0, 255.0) as u8
}

#[inline]
fn lerp_rgb(a: [u8; 3], b: [u8; 3], t: f32) -> [u8; 3] {
    let u = t.clamp(0.0, 1.0);
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * u).round() as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * u).round() as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * u).round() as u8,
    ]
}

#[inline]
fn blend_rgba(dst: [u8; 4], src: [u8; 4]) -> [u8; 4] {
    let a = src[3] as f32 / 255.0;
    let inv = 1.0 - a;
    [
        (src[0] as f32 * a + dst[0] as f32 * inv).round().clamp(0.0, 255.0) as u8,
        (src[1] as f32 * a + dst[1] as f32 * inv).round().clamp(0.0, 255.0) as u8,
        (src[2] as f32 * a + dst[2] as f32 * inv).round().clamp(0.0, 255.0) as u8,
        255,
    ]
}

// ---------------------------------------------------------------------------
// 2D vector overlay rasterizers
// ---------------------------------------------------------------------------

#[inline]
fn world_to_px(bounds: crate::schema::TerrainBounds, w: usize, h: usize, p: [f32; 2]) -> Vec2 {
    let u = (p[0] - bounds.min[0]) / bounds.width().max(1e-6);
    let v = (p[1] - bounds.min[1]) / bounds.depth().max(1e-6);
    Vec2::new(u * w as f32 - 0.5, v * h as f32 - 0.5)
}

fn world_poly_to_px(
    bounds: crate::schema::TerrainBounds,
    w: usize,
    h: usize,
    pts: &[[f32; 2]],
) -> Vec<Vec2> {
    pts.iter()
        .map(|&p| world_to_px(bounds, w, h, p))
        .collect()
}

fn region_outline_px(
    bounds: crate::schema::TerrainBounds,
    w: usize,
    h: usize,
    shape: &RegionShape,
) -> Vec<Vec2> {
    match shape {
        RegionShape::Circle { center, radius } => {
            let rx_px = (*radius / bounds.width().max(1e-6)) * w as f32;
            let rz_px = (*radius / bounds.depth().max(1e-6)) * h as f32;
            let approx_circ = TAU * rx_px.max(rz_px);
            let segs = (approx_circ * 0.5).ceil().clamp(24.0, 1024.0) as usize;
            let mut pts = Vec::with_capacity(segs);
            for i in 0..segs {
                let ang = TAU * (i as f32) / (segs as f32);
                let wx = center[0] + radius * ang.cos();
                let wz = center[1] + radius * ang.sin();
                pts.push(world_to_px(bounds, w, h, [wx, wz]));
            }
            pts
        }
        RegionShape::Rect { min, max } => vec![
            world_to_px(bounds, w, h, [min[0], min[1]]),
            world_to_px(bounds, w, h, [max[0], min[1]]),
            world_to_px(bounds, w, h, [max[0], max[1]]),
            world_to_px(bounds, w, h, [min[0], max[1]]),
        ],
        RegionShape::Polygon { points } => world_poly_to_px(bounds, w, h, points),
    }
}

fn draw_segment(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    a: Vec2,
    b: Vec2,
    thickness: f32,
    rgba: [u8; 4],
) {
    let half = (thickness * 0.5).max(0.5);
    let pad = half + 1.0;
    let x0 = (a.x.min(b.x) - pad).floor().max(0.0) as isize;
    let x1 = (a.x.max(b.x) + pad).ceil().min((w - 1) as f32) as isize;
    let y0 = (a.y.min(b.y) - pad).floor().max(0.0) as isize;
    let y1 = (a.y.max(b.y) + pad).ceil().min((h - 1) as f32) as isize;
    if x0 > x1 || y0 > y1 {
        return;
    }

    let ab = b - a;
    let len_sq = ab.length_squared();
    let base_a = rgba[3] as f32;

    for py in y0..=y1 {
        let row_off = (py as usize) * w;
        for px in x0..=x1 {
            let p = Vec2::new(px as f32, py as f32);
            let t = if len_sq > 1e-8 {
                ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let d = (p - (a + ab * t)).length();
            let cov = (half + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a_u8 = (base_a * cov).round().clamp(0.0, 255.0) as u8;
                let idx = row_off + px as usize;
                pixels[idx] = blend_rgba(pixels[idx], [rgba[0], rgba[1], rgba[2], a_u8]);
            }
        }
    }
}

fn draw_polyline(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    pts: &[Vec2],
    thickness: f32,
    rgba: [u8; 4],
) {
    for seg in pts.windows(2) {
        draw_segment(pixels, w, h, seg[0], seg[1], thickness, rgba);
    }
}

fn draw_closed_polyline(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    pts: &[Vec2],
    thickness: f32,
    rgba: [u8; 4],
) {
    if pts.len() < 2 {
        return;
    }
    for i in 0..pts.len() {
        draw_segment(pixels, w, h, pts[i], pts[(i + 1) % pts.len()], thickness, rgba);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_dashed_polyline(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    pts: &[Vec2],
    thickness: f32,
    dash_on: f32,
    dash_off: f32,
    rgba: [u8; 4],
) {
    let cycle = (dash_on + dash_off).max(1.0);
    let mut dist_accum = 0.0f32;
    for seg in pts.windows(2) {
        let a = seg[0];
        let b = seg[1];
        let len = (b - a).length();
        if len <= 1e-5 {
            continue;
        }
        let dir = (b - a) / len;
        let mut s = 0.0f32;
        while s < len {
            let phase = (dist_accum + s).rem_euclid(cycle);
            if phase < dash_on {
                let step = (dash_on - phase).min(len - s);
                draw_segment(
                    pixels,
                    w,
                    h,
                    a + dir * s,
                    a + dir * (s + step),
                    thickness,
                    rgba,
                );
                s += step;
            } else {
                let skip = (cycle - phase).min(len - s);
                s += skip.max(1e-3);
            }
        }
        dist_accum += len;
    }
}

fn draw_disc(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    center: Vec2,
    radius: f32,
    rgba: [u8; 4],
) {
    let pad = radius + 1.0;
    let x0 = (center.x - pad).floor().max(0.0) as isize;
    let x1 = (center.x + pad).ceil().min((w - 1) as f32) as isize;
    let y0 = (center.y - pad).floor().max(0.0) as isize;
    let y1 = (center.y + pad).ceil().min((h - 1) as f32) as isize;
    if x0 > x1 || y0 > y1 {
        return;
    }
    let base_a = rgba[3] as f32;
    for py in y0..=y1 {
        let row_off = (py as usize) * w;
        for px in x0..=x1 {
            let d = (Vec2::new(px as f32, py as f32) - center).length();
            let cov = (radius + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a_u8 = (base_a * cov).round().clamp(0.0, 255.0) as u8;
                let idx = row_off + px as usize;
                pixels[idx] = blend_rgba(pixels[idx], [rgba[0], rgba[1], rgba[2], a_u8]);
            }
        }
    }
}

fn draw_ring(
    pixels: &mut [[u8; 4]],
    w: usize,
    h: usize,
    center: Vec2,
    radius: f32,
    thickness: f32,
    rgba: [u8; 4],
) {
    let half = (thickness * 0.5).max(0.5);
    let pad = radius + half + 1.0;
    let x0 = (center.x - pad).floor().max(0.0) as isize;
    let x1 = (center.x + pad).ceil().min((w - 1) as f32) as isize;
    let y0 = (center.y - pad).floor().max(0.0) as isize;
    let y1 = (center.y + pad).ceil().min((h - 1) as f32) as isize;
    if x0 > x1 || y0 > y1 {
        return;
    }
    let base_a = rgba[3] as f32;
    for py in y0..=y1 {
        let row_off = (py as usize) * w;
        for px in x0..=x1 {
            let d = ((Vec2::new(px as f32, py as f32) - center).length() - radius).abs();
            let cov = (half + 0.5 - d).clamp(0.0, 1.0);
            if cov > 0.0 {
                let a_u8 = (base_a * cov).round().clamp(0.0, 255.0) as u8;
                let idx = row_off + px as usize;
                pixels[idx] = blend_rgba(pixels[idx], [rgba[0], rgba[1], rgba[2], a_u8]);
            }
        }
    }
}

fn draw_violation_marker(pixels: &mut [[u8; 4]], w: usize, h: usize, center: Vec2, radius: f32) {
    let arm = radius * 1.45;
    let halo = [38u8, 6, 6, 225];
    let red = [255u8, 38, 38, 255];

    draw_ring(pixels, w, h, center, radius, 3.2, halo);
    draw_segment(
        pixels,
        w,
        h,
        center + Vec2::new(-arm, 0.0),
        center + Vec2::new(arm, 0.0),
        3.0,
        halo,
    );
    draw_segment(
        pixels,
        w,
        h,
        center + Vec2::new(0.0, -arm),
        center + Vec2::new(0.0, arm),
        3.0,
        halo,
    );

    draw_ring(pixels, w, h, center, radius, 1.8, red);
    draw_segment(
        pixels,
        w,
        h,
        center + Vec2::new(-arm, 0.0),
        center + Vec2::new(arm, 0.0),
        1.6,
        red,
    );
    draw_segment(
        pixels,
        w,
        h,
        center + Vec2::new(0.0, -arm),
        center + Vec2::new(0.0, arm),
        1.6,
        red,
    );
}

// ---------------------------------------------------------------------------
// Cross-section elevation & 3D sightline profiles
// ---------------------------------------------------------------------------

/// Sample a cross-section elevation profile along `from..to` and verify exact
/// 3D line-of-sight between `(from, ground(from) + eye_height)` and
/// `(to, ground(to) + eye_height)`.
///
/// When `compiled_vol` is `Some`, 3D volumetric modifiers (arches, overhangs,
/// caves, CSG booleans) participate directly in sightline occlusion so overhead
/// arches and overhangs block sightlines while carved tunnels remain open air.
#[allow(clippy::too_many_arguments)]
pub fn sample_profile(
    spec: &TerrainSpec,
    field: &TerrainField,
    compiled_vol: Option<&CompiledVolumeModifiers>,
    name: &str,
    from: [f32; 2],
    to: [f32; 2],
    eye_height: f32,
    steps: usize,
) -> ProfileReport {
    let station_count = steps.clamp(4, 4096);
    let eye = if eye_height.is_finite() {
        eye_height.max(0.0)
    } else {
        DEFAULT_EYE_HEIGHT_M
    };

    let dx = to[0] - from[0];
    let dz = to[1] - from[1];
    let length_m = (dx * dx + dz * dz).sqrt();

    let mut samples = Vec::with_capacity(station_count);
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;

    for i in 0..station_count {
        let t = i as f32 / (station_count - 1) as f32;
        let wx = from[0] + dx * t;
        let wz = from[1] + dz * t;
        let wy = field.sample_height(wx, wz);
        min_y = min_y.min(wy);
        max_y = max_y.max(wy);
        samples.push([wx, wy, wz]);
    }

    if !min_y.is_finite() {
        min_y = 0.0;
        max_y = 0.0;
    }

    let mut max_grade = 0.0f32;
    let mut grade_sum = 0.0f32;
    let segs = station_count - 1;
    let ds = if segs > 0 { length_m / segs as f32 } else { 0.0 };
    if ds > 1e-6 {
        for seg in samples.windows(2) {
            let grade = (seg[1][1] - seg[0][1]).abs() / ds;
            if grade > max_grade {
                max_grade = grade;
            }
            grade_sum += grade;
        }
    }
    let mean_grade = if ds > 1e-6 && segs > 0 {
        grade_sum / segs as f32
    } else {
        0.0
    };

    let (sightline_clear, blocked_at) = if length_m <= 1e-6 {
        (true, None)
    } else {
        let p0 = Vec3::new(from[0], samples[0][1] + eye, from[1]);
        let p1 = Vec3::new(to[0], samples[station_count - 1][1] + eye, to[1]);
        check_sightline(spec, field, compiled_vol, p0, p1, station_count)
    };

    ProfileReport {
        name: name.to_string(),
        from,
        to,
        length_m,
        min_y,
        max_y,
        max_grade,
        mean_grade,
        sightline_clear,
        blocked_at,
        samples,
    }
}

fn eval_sightline_sdf(
    spec: &TerrainSpec,
    field: &TerrainField,
    compiled_vol: Option<&CompiledVolumeModifiers>,
    p: Vec3,
) -> f32 {
    match compiled_vol {
        Some(vol) => vol.evaluate(spec, field, p).sdf,
        None => p.y - field.sample_height(p.x, p.z),
    }
}

fn check_sightline(
    spec: &TerrainSpec,
    field: &TerrainField,
    compiled_vol: Option<&CompiledVolumeModifiers>,
    p0: Vec3,
    p1: Vec3,
    min_steps: usize,
) -> (bool, Option<[f32; 3]>) {
    const SOLID_EPS: f32 = -1e-4;
    let ray_len = (p1 - p0).length();
    if ray_len <= 1e-6 {
        return (true, None);
    }

    let grid_step = field.step_x.min(field.step_z).max(0.25);
    let target_step = if compiled_vol.is_some() {
        (grid_step * 0.5).min(0.4)
    } else {
        (grid_step * 0.5).min(0.5)
    };
    let march_steps = ((ray_len / target_step).ceil() as usize)
        .max(min_steps)
        .clamp(8, 65_536);

    let mut prev_t = 0.0f32;
    let s0 = eval_sightline_sdf(spec, field, compiled_vol, p0);
    if s0 < SOLID_EPS {
        return (false, Some(p0.to_array()));
    }

    for i in 1..=march_steps {
        let t = i as f32 / march_steps as f32;
        let p = p0.lerp(p1, t);
        let s = eval_sightline_sdf(spec, field, compiled_vol, p);
        if s < SOLID_EPS {
            // Refine the first entry into solid rock via bisection.
            let mut lo = prev_t;
            let mut hi = t;
            for _ in 0..8 {
                let mid = 0.5 * (lo + hi);
                let pm = p0.lerp(p1, mid);
                if eval_sightline_sdf(spec, field, compiled_vol, pm) < SOLID_EPS {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let hit = p0.lerp(p1, hi);
            return (false, Some(hit.to_array()));
        }
        prev_t = t;
    }

    (true, None)
}

// ---------------------------------------------------------------------------
// Automated gameplay invariant audit
// ---------------------------------------------------------------------------

/// Run automated quantitative gameplay invariant checks across regions, build
/// pads, lakes, roads, rivers, 3D caves, landmark sightlines, and world slopes.
pub fn audit_terrain(
    spec: &TerrainSpec,
    field: &TerrainField,
    compiled_vol: Option<&CompiledVolumeModifiers>,
    input: &AuditInput<'_>,
) -> TerrainAudit {
    let owned_vol = if compiled_vol.is_none() && spec.has_volumetric_3d() {
        Some(CompiledVolumeModifiers::compile(spec))
    } else {
        None
    };
    let vol = compiled_vol.or(owned_vol.as_ref());

    let mut issues = Vec::new();
    let mut region_stats = Vec::new();

    // 1. Elevation range & slope histogram across the entire field.
    let elevation_range = compute_elevation_range(field);
    let slope_histogram = compute_slope_histogram(field);

    // 2. Semantic region elevation & slope stats.
    for region in &spec.regions {
        let stats = measure_shape_stats(field, &region.id, "region", &region.shape, false);
        region_stats.push(stats.stats);
    }

    // 3. Pad elevation/slope stats + flatness (<= 3 deg) & lake flood clearance (>= water_y + 0.25 m).
    let lakes: Vec<(&LakeModifier, &RegionShape)> = spec
        .modifiers
        .iter()
        .filter_map(|m| match m {
            TerrainModifier::Lake(lake) => resolve_lake_shape(spec, lake).map(|s| (lake, s)),
            _ => None,
        })
        .collect();

    for modifier in &spec.modifiers {
        let TerrainModifier::Pad(pad) = modifier else {
            continue;
        };
        let Some(shape) = resolve_pad_shape(spec, pad) else {
            continue;
        };

        let measured = measure_shape_stats(field, &pad.id, "pad", shape, true);
        if measured.stats.max_slope_deg > MAX_PAD_SLOPE_DEG {
            issues.push(AuditIssue {
                severity: AuditSeverity::Error,
                category: "pad_flatness".to_string(),
                target: pad.id.clone(),
                message: format!(
                    "pad {:?} max slope {:.2} deg exceeds {:.1} deg flatness limit",
                    pad.id, measured.stats.max_slope_deg, MAX_PAD_SLOPE_DEG
                ),
                location: Some(measured.worst_slope_pos),
            });
        }

        for &(lake, lake_shape) in &lakes {
            let shore_run = (lake.depth
                / lake
                    .shore_slope_deg
                    .clamp(5.0, 85.0)
                    .to_radians()
                    .tan())
            .clamp(4.0, 64.0);
            let near_margin = pad.skirt_width.max(0.0) + shore_run + 8.0;

            if pad_near_lake(field, shape, lake_shape, near_margin) {
                let min_allowed = lake.water_y + MIN_PAD_FLOOD_CLEARANCE_M;
                if measured.stats.min_y < min_allowed {
                    issues.push(AuditIssue {
                        severity: AuditSeverity::Error,
                        category: "pad_flood".to_string(),
                        target: pad.id.clone(),
                        message: format!(
                            "pad {:?} min elevation {:.2} m is below flood clearance {:.2} m for lake {:?} (water_y {:.2} m)",
                            pad.id,
                            measured.stats.min_y,
                            min_allowed,
                            lake.id,
                            lake.water_y
                        ),
                        location: Some(measured.min_y_pos),
                    });
                }
            }
        }

        region_stats.push(measured.stats);
    }

    // 4. Road grade compliance.
    for (road_id, observed_max_grade, max_grade_limit, centerline) in input.road_checks {
        if *observed_max_grade > *max_grade_limit + ROAD_GRADE_TOLERANCE {
            let loc = steepest_point_on_polyline(field, centerline);
            issues.push(AuditIssue {
                severity: AuditSeverity::Error,
                category: "road_grade".to_string(),
                target: road_id.clone(),
                message: format!(
                    "road {:?} max grade {:.1}% exceeds limit {:.1}%",
                    road_id,
                    observed_max_grade * 100.0,
                    max_grade_limit * 100.0
                ),
                location: loc,
            });
        }
    }

    // 5. River monotonicity compliance.
    for (river_id, monotonic) in input.river_monotonic {
        if !*monotonic {
            let loc = locate_river_issue(spec, field, river_id);
            issues.push(AuditIssue {
                severity: AuditSeverity::Error,
                category: "river_monotonicity".to_string(),
                target: river_id.clone(),
                message: format!("river {:?} fails downhill monotonicity invariant", river_id),
                location: loc,
            });
        }
    }

    // 6. Cave capsule vertical headroom clearance.
    let min_headroom_req =
        if input.min_cave_headroom_m.is_finite() && input.min_cave_headroom_m > 0.0 {
            input.min_cave_headroom_m
        } else {
            DEFAULT_MIN_CAVE_HEADROOM_M
        };

    let mut cave_checks = Vec::new();
    for modifier in &spec.modifiers {
        let TerrainModifier::Cave(cave) = modifier else {
            continue;
        };
        let check = audit_cave_clearance(spec, field, vol, cave, min_headroom_req);
        if !check.ok {
            issues.push(AuditIssue {
                severity: AuditSeverity::Error,
                category: "cave_clearance".to_string(),
                target: cave.id.clone(),
                message: format!(
                    "cave {:?} vertical headroom {:.2} m is below required {:.2} m",
                    cave.id, check.min_headroom_m, check.required_headroom_m
                ),
                location: check.worst_location,
            });
        }
        cave_checks.push(check);
    }

    // 7. Landmark sightline checks.
    let mut sightline_checks = Vec::with_capacity(input.sightlines.len());
    for query in input.sightlines {
        let report = sample_profile(
            spec,
            field,
            vol,
            &query.name,
            query.from,
            query.to,
            query.eye_height,
            64,
        );
        if !report.sightline_clear {
            issues.push(AuditIssue {
                severity: AuditSeverity::Error,
                category: "sightline".to_string(),
                target: query.name.clone(),
                message: format!(
                    "sightline {:?} from [{:.1}, {:.1}] to [{:.1}, {:.1}] is occluded",
                    query.name, query.from[0], query.from[1], query.to[0], query.to[1]
                ),
                location: report.blocked_at,
            });
        }
        sightline_checks.push(report);
    }

    let ok = !issues.iter().any(|i| i.severity == AuditSeverity::Error);
    TerrainAudit {
        ok,
        issues,
        region_stats,
        elevation_range,
        slope_histogram,
        cave_checks,
        sightline_checks,
    }
}

fn resolve_pad_shape<'a>(spec: &'a TerrainSpec, pad: &'a PadModifier) -> Option<&'a RegionShape> {
    pad.shape.as_ref().or_else(|| {
        pad.region
            .as_deref()
            .and_then(|id| spec.region(id))
            .map(|r| &r.shape)
    })
}

fn resolve_lake_shape<'a>(
    spec: &'a TerrainSpec,
    lake: &'a LakeModifier,
) -> Option<&'a RegionShape> {
    lake.shape.as_ref().or_else(|| {
        lake.region
            .as_deref()
            .and_then(|id| spec.region(id))
            .map(|r| &r.shape)
    })
}

struct MeasuredShape {
    stats: RegionStats,
    min_y_pos: [f32; 3],
    worst_slope_pos: [f32; 3],
}

fn measure_shape_stats(
    field: &TerrainField,
    id: &str,
    kind: &str,
    shape: &RegionShape,
    interior_slope_inset: bool,
) -> MeasuredShape {
    let (lo, hi) = shape.aabb_xz();
    let max_col = field.cols.saturating_sub(1) as f32;
    let max_row = field.rows.saturating_sub(1) as f32;

    let ix0 = (((lo[0] - field.bounds.min[0]) / field.step_x.max(1e-6))
        .floor()
        .clamp(0.0, max_col)) as usize;
    let ix1 = (((hi[0] - field.bounds.min[0]) / field.step_x.max(1e-6))
        .ceil()
        .clamp(0.0, max_col)) as usize;
    let iz0 = (((lo[1] - field.bounds.min[1]) / field.step_z.max(1e-6))
        .floor()
        .clamp(0.0, max_row)) as usize;
    let iz1 = (((hi[1] - field.bounds.min[1]) / field.step_z.max(1e-6))
        .ceil()
        .clamp(0.0, max_row)) as usize;

    let inset = field.step_x.max(field.step_z);

    let mut count = 0usize;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut sum_y = 0.0f64;
    let mut min_y_pos = [0.0f32; 3];

    let mut all_slope_sum = 0.0f64;
    let mut all_max_slope = 0.0f32;
    let mut all_worst_slope_pos = [0.0f32; 3];

    let mut inner_count = 0usize;
    let mut inner_slope_sum = 0.0f64;
    let mut inner_max_slope = 0.0f32;
    let mut inner_worst_slope_pos = [0.0f32; 3];

    if !field.is_empty() {
        for iz in iz0..=iz1 {
            for ix in ix0..=ix1 {
                let [wx, wz] = field.cell_world_xz(ix, iz);
                let sd = region_signed_distance(shape, wx, wz);
                if sd > 0.0 {
                    continue;
                }
                let idx = field.index(ix, iz);
                let y = field.heights[idx];
                let slope = field.slope_deg[idx];

                count += 1;
                sum_y += y as f64;
                if y < min_y {
                    min_y = y;
                    min_y_pos = [wx, y, wz];
                }
                if y > max_y {
                    max_y = y;
                }

                all_slope_sum += slope as f64;
                if slope >= all_max_slope {
                    all_max_slope = slope;
                    all_worst_slope_pos = [wx, y, wz];
                }

                // For flat pads, central-difference slopes on the outer 1-cell border
                // straddle the surrounding skirt; evaluate pad flatness on interior cells
                // whenever at least one interior cell exists.
                if interior_slope_inset && sd <= -inset {
                    inner_count += 1;
                    inner_slope_sum += slope as f64;
                    if slope >= inner_max_slope {
                        inner_max_slope = slope;
                        inner_worst_slope_pos = [wx, y, wz];
                    }
                }
            }
        }
    }

    if count == 0 {
        let [cx, cz] = shape.center_xz();
        let cy = field.sample_height(cx, cz);
        let cs = field.sample_slope_deg(cx, cz);
        return MeasuredShape {
            stats: RegionStats {
                id: id.to_string(),
                kind: kind.to_string(),
                sample_count: 1,
                min_y: cy,
                max_y: cy,
                mean_y: cy,
                mean_slope_deg: cs,
                max_slope_deg: cs,
            },
            min_y_pos: [cx, cy, cz],
            worst_slope_pos: [cx, cy, cz],
        };
    }

    let (mean_slope_deg, max_slope_deg, worst_slope_pos) =
        if interior_slope_inset && inner_count > 0 {
            (
                (inner_slope_sum / inner_count as f64) as f32,
                inner_max_slope,
                inner_worst_slope_pos,
            )
        } else {
            (
                (all_slope_sum / count as f64) as f32,
                all_max_slope,
                all_worst_slope_pos,
            )
        };

    MeasuredShape {
        stats: RegionStats {
            id: id.to_string(),
            kind: kind.to_string(),
            sample_count: count,
            min_y,
            max_y,
            mean_y: (sum_y / count as f64) as f32,
            mean_slope_deg,
            max_slope_deg,
        },
        min_y_pos,
        worst_slope_pos,
    }
}

fn pad_near_lake(
    field: &TerrainField,
    pad_shape: &RegionShape,
    lake_shape: &RegionShape,
    margin: f32,
) -> bool {
    let (p_lo, p_hi) = pad_shape.aabb_xz();
    let (l_lo, l_hi) = lake_shape.aabb_xz();
    if p_hi[0] + margin < l_lo[0]
        || p_lo[0] - margin > l_hi[0]
        || p_hi[1] + margin < l_lo[1]
        || p_lo[1] - margin > l_hi[1]
    {
        return false;
    }

    let pc = pad_shape.center_xz();
    if region_signed_distance(lake_shape, pc[0], pc[1]) <= margin {
        return true;
    }
    let lc = lake_shape.center_xz();
    if region_signed_distance(pad_shape, lc[0], lc[1]) <= margin {
        return true;
    }

    if field.is_empty() {
        return false;
    }
    let max_col = field.cols.saturating_sub(1) as f32;
    let max_row = field.rows.saturating_sub(1) as f32;
    let ix0 = (((p_lo[0] - field.bounds.min[0]) / field.step_x.max(1e-6))
        .floor()
        .clamp(0.0, max_col)) as usize;
    let ix1 = (((p_hi[0] - field.bounds.min[0]) / field.step_x.max(1e-6))
        .ceil()
        .clamp(0.0, max_col)) as usize;
    let iz0 = (((p_lo[1] - field.bounds.min[1]) / field.step_z.max(1e-6))
        .floor()
        .clamp(0.0, max_row)) as usize;
    let iz1 = (((p_hi[1] - field.bounds.min[1]) / field.step_z.max(1e-6))
        .ceil()
        .clamp(0.0, max_row)) as usize;

    for iz in iz0..=iz1 {
        for ix in ix0..=ix1 {
            let [wx, wz] = field.cell_world_xz(ix, iz);
            if region_signed_distance(pad_shape, wx, wz) <= 0.0
                && region_signed_distance(lake_shape, wx, wz) <= margin
            {
                return true;
            }
        }
    }
    false
}

fn compute_elevation_range(field: &TerrainField) -> [f32; 2] {
    if field.heights.is_empty() {
        return [0.0, 0.0];
    }
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for &h in &field.heights {
        if h.is_finite() {
            lo = lo.min(h);
            hi = hi.max(h);
        }
    }
    if lo.is_finite() && hi.is_finite() {
        [lo, hi]
    } else {
        [0.0, 0.0]
    }
}

fn compute_slope_histogram(field: &TerrainField) -> SlopeHistogram {
    if field.slope_deg.is_empty() {
        return SlopeHistogram::default();
    }
    let mut c0 = 0usize;
    let mut c1 = 0usize;
    let mut c2 = 0usize;
    let mut c3 = 0usize;
    for &s in &field.slope_deg {
        if s < 15.0 {
            c0 += 1;
        } else if s < 30.0 {
            c1 += 1;
        } else if s < 45.0 {
            c2 += 1;
        } else {
            c3 += 1;
        }
    }
    let inv = 100.0 / field.slope_deg.len() as f32;
    SlopeHistogram {
        flat_0_15: c0 as f32 * inv,
        gentle_15_30: c1 as f32 * inv,
        steep_30_45: c2 as f32 * inv,
        cliff_45_plus: c3 as f32 * inv,
    }
}

fn steepest_point_on_polyline(field: &TerrainField, pts: &[[f32; 2]]) -> Option<[f32; 3]> {
    if pts.is_empty() {
        return None;
    }
    if pts.len() == 1 {
        let [x, z] = pts[0];
        return Some([x, field.sample_height(x, z), z]);
    }
    let mut best_grade = -1.0f32;
    let mut best_pos = [pts[0][0], field.sample_height(pts[0][0], pts[0][1]), pts[0][1]];
    for seg in pts.windows(2) {
        let dx = seg[1][0] - seg[0][0];
        let dz = seg[1][1] - seg[0][1];
        let ds = (dx * dx + dz * dz).sqrt();
        if ds <= 1e-6 {
            continue;
        }
        let h0 = field.sample_height(seg[0][0], seg[0][1]);
        let h1 = field.sample_height(seg[1][0], seg[1][1]);
        let grade = (h1 - h0).abs() / ds;
        if grade > best_grade {
            best_grade = grade;
            let mx = 0.5 * (seg[0][0] + seg[1][0]);
            let mz = 0.5 * (seg[0][1] + seg[1][1]);
            best_pos = [mx, field.sample_height(mx, mz), mz];
        }
    }
    Some(best_pos)
}

fn locate_river_issue(spec: &TerrainSpec, field: &TerrainField, river_id: &str) -> Option<[f32; 3]> {
    let river = spec.modifiers.iter().find_map(|m| match m {
        TerrainModifier::River(r) if r.id == river_id => Some(r),
        _ => None,
    })?;
    let RiverSource::Spline { points } = &river.source else {
        return None;
    };
    if points.is_empty() {
        return None;
    }
    for seg in points.windows(2) {
        let h0 = field.sample_height(seg[0][0], seg[0][1]);
        let h1 = field.sample_height(seg[1][0], seg[1][1]);
        if h1 > h0 + 0.05 {
            return Some([seg[1][0], h1, seg[1][1]]);
        }
    }
    let mid = points[points.len() / 2];
    Some([mid[0], field.sample_height(mid[0], mid[1]), mid[1]])
}

fn audit_cave_clearance(
    spec: &TerrainSpec,
    field: &TerrainField,
    compiled_vol: Option<&CompiledVolumeModifiers>,
    cave: &crate::schema::CaveModifier,
    required_headroom_m: f32,
) -> CaveClearanceCheck {
    let Some(vol) = compiled_vol else {
        return CaveClearanceCheck {
            id: cave.id.clone(),
            ok: false,
            stations_checked: 0,
            min_headroom_m: 0.0,
            required_headroom_m,
            worst_location: cave.points.first().copied(),
        };
    };

    if cave.points.len() < 2 {
        return CaveClearanceCheck {
            id: cave.id.clone(),
            ok: false,
            stations_checked: 0,
            min_headroom_m: 0.0,
            required_headroom_m,
            worst_location: cave.points.first().copied(),
        };
    }

    // Build evenly spaced stations along the cave centerline, including vertices.
    let mut stations: Vec<([f32; 3], f32)> = Vec::new();
    for i in 0..cave.points.len() - 1 {
        let a = Vec3::from_array(cave.points[i]);
        let b = Vec3::from_array(cave.points[i + 1]);
        let ra = cave.radii.get(i).copied().unwrap_or(cave.radius).max(0.25);
        let rb = cave
            .radii
            .get(i + 1)
            .copied()
            .unwrap_or(cave.radius)
            .max(0.25);
        let seg_len = (b - a).length();
        let target_ds = (ra.min(rb) * 0.6).clamp(1.0, 3.0);
        let sub = ((seg_len / target_ds).ceil() as usize).clamp(1, 1024);
        let start_k = if i == 0 { 0 } else { 1 };
        for k in start_k..=sub {
            let t = k as f32 / sub as f32;
            let p = a.lerp(b, t);
            let r = ra + (rb - ra) * t;
            stations.push((p.to_array(), r));
        }
    }

    let mut enclosed_min = f32::INFINITY;
    let mut worst_loc: Option<[f32; 3]> = None;

    for &(pt, r) in &stations {
        let [x, cy, z] = pt;
        let ground_y = field.sample_height(x, z);
        let margin = r + cave.roughness_amplitude.max(0.0) + 4.0;
        let y_lo = (cy - margin).min(spec.bounds.min_y - 2.0);
        let y_hi = (cy + margin).max(ground_y + 2.0).min(spec.bounds.max_y + 4.0);
        let step = (r * 0.12).clamp(0.1, 0.25);

        let hits = raycast_column(vol, spec, field, x, z, y_lo, y_hi, step);
        let s_start = vol.evaluate(spec, field, Vec3::new(x, y_lo, z)).sdf;

        let mut in_air = s_start > 0.0;
        let mut air_start = if in_air { Some(y_lo) } else { None };
        let mut cavities: Vec<(f32, f32)> = Vec::new();
        for hit in &hits {
            if !in_air {
                in_air = true;
                air_start = Some(hit.y);
            } else {
                in_air = false;
                if let Some(y_floor) = air_start.take() {
                    cavities.push((y_floor, hit.y));
                }
            }
        }
        let open_sky_floor = if in_air { air_start } else { None };

        // Measure headroom for the cavity containing `cy`, or detect pinch/collapse.
        let station_headroom: Option<f32> = if let Some(&(yf, yc)) =
            cavities.iter().find(|&&(yf, yc)| cy >= yf - 0.05 && cy <= yc + 0.05)
        {
            Some((yc - yf).max(0.0))
        } else if open_sky_floor.is_some_and(|yf| cy >= yf - 0.05) {
            // Open sky above portal / unroofed mouth: unobstructed headroom.
            None
        } else {
            // Centerline point sits inside solid rock: check if a shifted cavity overlaps
            // the nominal tunnel band `[cy - r, cy + r]`.
            let band_lo = cy - r;
            let band_hi = cy + r;
            let overlapping = cavities
                .iter()
                .filter(|&&(yf, yc)| yc >= band_lo && yf <= band_hi)
                .map(|&(yf, yc)| (yc - yf).max(0.0))
                .fold(None, |acc: Option<f32>, h| Some(acc.map_or(h, |a| a.max(h))));
            if let Some(h) = overlapping {
                Some(h)
            } else if open_sky_floor.is_some_and(|yf| yf <= band_hi) && cy >= ground_y - 0.25 {
                None
            } else {
                // Tunnel is completely pinched shut / collapsed at this station.
                Some(0.0)
            }
        };

        if let Some(headroom) = station_headroom
            && headroom < enclosed_min
        {
            enclosed_min = headroom;
            worst_loc = Some(pt);
        }
    }

    let (min_headroom_m, ok) = if enclosed_min.is_finite() {
        (enclosed_min, enclosed_min >= required_headroom_m)
    } else {
        // Every station was open-sky (unroofed): report finite generous clearance.
        let open_clearance = spec.bounds.height().max(required_headroom_m);
        (open_clearance, true)
    };

    CaveClearanceCheck {
        id: cave.id.clone(),
        ok,
        stations_checked: stations.len(),
        min_headroom_m,
        required_headroom_m,
        worst_location: if ok { None } else { worst_loc },
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::TerrainSpec;
    use serde_json::json;

    fn rich_island_spec() -> TerrainSpec {
        serde_json::from_value(json!({
            "id": "inspect_island",
            "seed": 19,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -32, "maxY": 160 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "harbor_zone",
                    "shape": { "type": "circle", "center": [-24, 18], "radius": 14 },
                    "falloff": 6
                },
                {
                    "id": "watchtower_rect",
                    "shape": { "type": "rect", "min": [16, -34], "max": [38, -14] },
                    "falloff": 6
                },
                {
                    "id": "tri_plaza",
                    "shape": { "type": "polygon", "points": [[-8, -32], [10, -28], [0, -10]] },
                    "falloff": 4
                }
            ],
            "modifiers": [
                { "kind": "landform", "primitive": "island", "amplitude": 55, "wavelength": 64 },
                { "kind": "erosion", "iterations": 24 },
                {
                    "kind": "cave",
                    "id": "sea_cave",
                    "points": [[-10, 8, 12], [0, 8, 12], [12, 8, 14]],
                    "radius": 3.5
                },
                {
                    "kind": "arch",
                    "id": "stone_arch",
                    "start": [-12, 18, -18],
                    "end": [12, 18, -18],
                    "rise": 9.0,
                    "thickness": 2.5,
                    "width": 4.0
                }
            ]
        }))
        .expect("rich island spec parses")
    }

    fn pixel_luma_variance(img: &engine::image::Image) -> f64 {
        let n = img.pixels.len() as f64;
        if n <= 1.0 {
            return 0.0;
        }
        let lumas: Vec<f64> = img
            .pixels
            .iter()
            .map(|&[r, g, b, _]| 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64)
            .collect();
        let mean = lumas.iter().sum::<f64>() / n;
        lumas.iter().map(|&l| (l - mean).powi(2)).sum::<f64>() / n
    }

    #[test]
    fn render_topo_png_generates_valid_non_blank_maps_for_all_modes() {
        let spec = rich_island_spec();
        let field = TerrainField::evaluate_base(&spec).expect("evaluate island");

        let overlay = TopoOverlay {
            road_paths: vec![vec![[-24.0, 18.0], [0.0, 0.0], [26.0, -24.0]]],
            river_paths: vec![vec![[0.0, -4.0], [18.0, 14.0], [42.0, 36.0]]],
            violation_points: vec![[12.0, 8.0]],
        };

        let modes = [
            TopoMode::Composite,
            TopoMode::Relief,
            TopoMode::Slope,
            TopoMode::Flow,
            TopoMode::Wear,
            TopoMode::Sediment,
            TopoMode::Talus,
            TopoMode::Wetness,
            TopoMode::SkyOcclusion,
        ];

        let mut relief_bytes = Vec::new();
        for mode in modes {
            let bytes = render_topo_png(&spec, &field, mode, 256, 5.0, &overlay)
                .unwrap_or_else(|e| panic!("render {mode:?} failed: {e}"));
            assert!(
                bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
                "{mode:?} output must have valid PNG magic signature"
            );
            let decoded = engine::image::Image::decode(&bytes)
                .unwrap_or_else(|e| panic!("decode {mode:?} PNG failed: {e}"));
            assert_eq!((decoded.w, decoded.h), (256, 256), "{mode:?} dimensions");
            assert_eq!(decoded.pixels.len(), 256 * 256);

            let var = pixel_luma_variance(&decoded);
            assert!(
                var > 5.0,
                "{mode:?} map appears blank or flat (luma variance {var:.2})"
            );

            if mode == TopoMode::Composite {
                // Verify 2px dark divider lines at center columns/rows (127..=128).
                for idx in [127usize, 128] {
                    let h_px = decoded.pixels[idx * 256 + 64];
                    let v_px = decoded.pixels[64 * 256 + idx];
                    assert_eq!(h_px, [16, 18, 22, 255], "composite horizontal divider at row {idx}");
                    assert_eq!(v_px, [16, 18, 22, 255], "composite vertical divider at col {idx}");
                }
            }
            if mode == TopoMode::Relief {
                relief_bytes = bytes;
            }
        }

        // Verify size clamping (`64` -> `128`, `0` -> `512`, `>1024` preserved up to `4096`) and determinism.
        let small = render_topo_png(&spec, &field, TopoMode::Slope, 64, 5.0, &overlay).unwrap();
        let small_img = engine::image::Image::decode(&small).unwrap();
        assert_eq!((small_img.w, small_img.h), (128, 128));

        let hi_res = render_topo_png(&spec, &field, TopoMode::Slope, 1280, 5.0, &overlay).unwrap();
        let hi_res_img = engine::image::Image::decode(&hi_res).unwrap();
        assert_eq!((hi_res_img.w, hi_res_img.h), (1280, 1280));

        let relief_repeat =
            render_topo_png(&spec, &field, TopoMode::Relief, 256, 5.0, &overlay).unwrap();
        assert_eq!(relief_bytes, relief_repeat, "topo rendering must be deterministic");
    }

    #[test]
    fn sample_profile_detects_clear_and_ridge_blocked_sightlines() {
        // 1. Flat ground -> clear sightline.
        let flat_spec: TerrainSpec = serde_json::from_value(json!({
            "id": "flat_sight",
            "seed": 1,
            "bounds": { "min": [-48, -48], "max": [48, 48], "minY": -16, "maxY": 80 },
            "partitionSize": 48,
            "resolution": "draft",
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 10.0 }
            ]
        }))
        .unwrap();
        let flat_field = TerrainField::evaluate_base(&flat_spec).unwrap();
        let clear = sample_profile(
            &flat_spec,
            &flat_field,
            None,
            "flat_span",
            [-30.0, 0.0],
            [30.0, 0.0],
            1.7,
            32,
        );
        assert!(clear.sightline_clear, "flat terrain sightline must be clear");
        assert!(clear.blocked_at.is_none());
        assert!((clear.length_m - 60.0).abs() < 1e-4);
        assert!((clear.min_y - 10.0).abs() < 1e-4 && (clear.max_y - 10.0).abs() < 1e-4);
        assert!(clear.max_grade < 1e-4 && clear.mean_grade < 1e-4);
        assert_eq!(clear.samples.len(), 32);

        // 2. Central ridge wall -> blocked sightline with accurate `blocked_at`.
        let mut ridge_field = flat_field.clone();
        for iz in 0..ridge_field.rows {
            for ix in 0..ridge_field.cols {
                let [wx, _wz] = ridge_field.cell_world_xz(ix, iz);
                let ridge = (14.0 - 1.4 * wx.abs()).max(0.0);
                let idx = ridge_field.index(ix, iz);
                ridge_field.heights[idx] = 10.0 + ridge;
            }
        }
        ridge_field.recompute_derivatives();

        let blocked = sample_profile(
            &flat_spec,
            &ridge_field,
            None,
            "across_ridge",
            [-30.0, 0.0],
            [30.0, 0.0],
            1.7,
            32,
        );
        assert!(!blocked.sightline_clear, "ridge must block sightline");
        let hit = blocked.blocked_at.expect("ridge must report blocked_at");
        assert!(
            hit[0] < 0.0 && hit[0] > -12.0,
            "sightline from -30 to +30 should hit near-side ridge face, got {hit:?}"
        );
        assert!(blocked.max_y > 22.0 && blocked.max_grade > 0.5);

        // 3. Low overhead stone arch on flat ground -> heightfield-only says clear,
        //    volumetric SDF check detects exact arch occlusion!
        let arch_spec: TerrainSpec = serde_json::from_value(json!({
            "id": "arch_sight",
            "seed": 3,
            "bounds": { "min": [-48, -48], "max": [48, 48], "minY": -16, "maxY": 80 },
            "partitionSize": 48,
            "resolution": "draft",
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 0.0 },
                {
                    "kind": "arch",
                    "id": "low_bridge",
                    "start": [-14, 0, 0],
                    "end": [14, 0, 0],
                    "rise": 3.0,
                    "thickness": 2.6,
                    "width": 5.0,
                    "roughnessAmplitude": 0.0
                }
            ]
        }))
        .unwrap();
        let arch_field = TerrainField::evaluate_base(&arch_spec).unwrap();
        let compiled = CompiledVolumeModifiers::compile(&arch_spec);

        // Eye ray at y = 2.6 passes straight through arch deck (around y in [1.7, 4.3] at z=0).
        let hf_only = sample_profile(
            &arch_spec,
            &arch_field,
            None,
            "arch_hf_only",
            [0.0, -24.0],
            [0.0, 24.0],
            2.6,
            24,
        );
        assert!(hf_only.sightline_clear, "heightfield alone cannot see overhead arch");

        let vol_blocked = sample_profile(
            &arch_spec,
            &arch_field,
            Some(&compiled),
            "arch_vol_blocked",
            [0.0, -24.0],
            [0.0, 24.0],
            2.6,
            24,
        );
        assert!(
            !vol_blocked.sightline_clear,
            "low overhead arch must occlude sightline when volumetric SDF is provided"
        );
        let arch_hit = vol_blocked.blocked_at.expect("arch hit coordinate");
        assert!(
            arch_hit[2] < 0.0 && arch_hit[2] > -4.0,
            "sightline from z=-24 should hit near face of arch around z=-2.5, got {arch_hit:?}"
        );

        // Crouched eye ray at y = 0.6 passes cleanly underneath the arch deck (underside ~1.7 m).
        let vol_under = sample_profile(
            &arch_spec,
            &arch_field,
            Some(&compiled),
            "arch_under",
            [0.0, -24.0],
            [0.0, 24.0],
            0.6,
            24,
        );
        assert!(
            vol_under.sightline_clear,
            "low ray passing cleanly beneath arch should be clear, got {:?}",
            vol_under.blocked_at
        );
    }

    #[test]
    fn audit_terrain_passes_clean_scene_and_catches_pinched_cave_steep_road_and_blocked_sightline()
    {
        // --- Clean scene: flat plateau, dry pad above lake, generous cave, valid road/river/sightline ---
        let clean_spec: TerrainSpec = serde_json::from_value(json!({
            "id": "clean_world",
            "seed": 11,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -16, "maxY": 96 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "village_zone",
                    "shape": { "type": "circle", "center": [-24, -20], "radius": 12 },
                    "falloff": 4
                },
                {
                    "id": "pond_zone",
                    "shape": { "type": "circle", "center": [26, 26], "radius": 12 },
                    "falloff": 4
                }
            ],
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 24.0 },
                { "kind": "pad", "id": "village_pad", "region": "village_zone", "elevation": 24.0 },
                { "kind": "lake", "id": "pond", "region": "pond_zone", "waterY": 20.0, "depth": 4.0 },
                {
                    "kind": "cave",
                    "id": "wide_grotto",
                    "points": [[-16, 10, 24], [0, 10, 24], [16, 10, 24]],
                    "radius": 4.0,
                    "floorFlatness": 0.75,
                    "roughnessAmplitude": 0.2
                }
            ]
        }))
        .unwrap();
        let clean_field = TerrainField::evaluate_base(&clean_spec).unwrap();
        let clean_vol = CompiledVolumeModifiers::compile(&clean_spec);

        let clean_roads = vec![(
            "main_road".to_string(),
            0.06,
            0.09,
            vec![[-24.0, -20.0], [0.0, -10.0], [20.0, -20.0]],
        )];
        let clean_rivers = vec![("creek".to_string(), true)];
        let clean_sightlines = vec![SightlineQuery {
            name: "harbor_to_ridge".to_string(),
            from: [-30.0, -20.0],
            to: [30.0, -20.0],
            eye_height: 1.7,
        }];
        let clean_input = AuditInput {
            road_checks: &clean_roads,
            river_monotonic: &clean_rivers,
            sightlines: &clean_sightlines,
            min_cave_headroom_m: 2.2,
        };

        let clean_audit = audit_terrain(&clean_spec, &clean_field, Some(&clean_vol), &clean_input);
        assert!(
            clean_audit.ok && clean_audit.issues.is_empty(),
            "clean scene should pass audit with zero issues, got: {:?}",
            clean_audit.issues
        );
        assert_eq!(clean_audit.cave_checks.len(), 1);
        assert!(
            clean_audit.cave_checks[0].ok && clean_audit.cave_checks[0].min_headroom_m > 5.0,
            "wide cave should report generous headroom, got {:?}",
            clean_audit.cave_checks[0]
        );
        assert_eq!(clean_audit.sightline_checks.len(), 1);
        assert!(clean_audit.sightline_checks[0].sightline_clear);
        let hist = clean_audit.slope_histogram;
        let hist_sum = hist.flat_0_15 + hist.gentle_15_30 + hist.steep_30_45 + hist.cliff_45_plus;
        assert!(
            (hist_sum - 100.0).abs() < 1e-3 && hist.flat_0_15 > 88.0,
            "slope histogram should sum to 100% and stay mostly flat outside carved lake banks, got {hist:?}"
        );
        assert!(clean_audit.region_stats.iter().any(|r| r.id == "village_zone" && r.kind == "region"));
        assert!(clean_audit.region_stats.iter().any(|r| r.id == "village_pad" && r.kind == "pad"));

        // --- Broken scene: pinched cave, steep road, non-monotonic river, flooded/sloped pad, blocked sightline ---
        let broken_spec: TerrainSpec = serde_json::from_value(json!({
            "id": "broken_world",
            "seed": 12,
            "bounds": { "min": [-64, -64], "max": [64, 64], "minY": -16, "maxY": 96 },
            "partitionSize": 64,
            "resolution": "draft",
            "regions": [
                {
                    "id": "flood_pad_zone",
                    "shape": { "type": "circle", "center": [24, 24], "radius": 10 },
                    "falloff": 4
                },
                {
                    "id": "flood_lake_zone",
                    "shape": { "type": "circle", "center": [24, 24], "radius": 16 },
                    "falloff": 4
                }
            ],
            "modifiers": [
                { "kind": "landform", "primitive": "flat", "blend": "replace", "offsetY": 24.0 },
                { "kind": "pad", "id": "bad_pad", "region": "flood_pad_zone" },
                { "kind": "lake", "id": "high_lake", "region": "flood_lake_zone", "waterY": 24.5, "depth": 4.0 },
                {
                    "kind": "cave",
                    "id": "pinched_tunnel",
                    "points": [[-16, 10, -24], [0, 10, -24], [16, 10, -24]],
                    "radius": 3.5,
                    "radii": [3.5, 0.9, 3.5],
                    "floorFlatness": 0.8,
                    "roughnessAmplitude": 0.1
                }
            ]
        }))
        .unwrap();

        let mut broken_field = TerrainField::evaluate_base(&broken_spec).unwrap();
        // Inject a sharp ridge along x = 0 (blocks sightline from -30 to +30)
        // AND tilt the pad region > 8 deg so pad flatness also fails!
        for iz in 0..broken_field.rows {
            for ix in 0..broken_field.cols {
                let [wx, wz] = broken_field.cell_world_xz(ix, iz);
                let idx = broken_field.index(ix, iz);
                let ridge = (16.0 - 1.6 * wx.abs()).max(0.0);
                let pad_tilt = if wx > 10.0 && wz > 10.0 {
                    0.22 * (wx - 24.0)
                } else {
                    0.0
                };
                broken_field.heights[idx] = 24.0 + ridge + pad_tilt;
            }
        }
        broken_field.recompute_derivatives();

        let broken_vol = CompiledVolumeModifiers::compile(&broken_spec);
        let bad_roads = vec![(
            "steep_pass".to_string(),
            0.18,
            0.09,
            vec![[-20.0, 0.0], [0.0, 0.0], [20.0, 0.0]],
        )];
        let bad_rivers = vec![("uphill_stream".to_string(), false)];
        let bad_sightlines = vec![SightlineQuery {
            name: "blocked_vista".to_string(),
            from: [-30.0, 0.0],
            to: [30.0, 0.0],
            eye_height: 1.7,
        }];
        let broken_input = AuditInput {
            road_checks: &bad_roads,
            river_monotonic: &bad_rivers,
            sightlines: &bad_sightlines,
            min_cave_headroom_m: 2.2,
        };

        let broken_audit =
            audit_terrain(&broken_spec, &broken_field, Some(&broken_vol), &broken_input);
        assert!(!broken_audit.ok, "broken scene must fail audit");

        let categories: Vec<&str> = broken_audit
            .issues
            .iter()
            .map(|i| i.category.as_str())
            .collect();
        assert!(
            categories.contains(&"cave_clearance"),
            "must catch pinched cave, got {categories:?}"
        );
        assert!(
            categories.contains(&"road_grade"),
            "must catch steep road, got {categories:?}"
        );
        assert!(
            categories.contains(&"river_monotonicity"),
            "must catch non-monotonic river, got {categories:?}"
        );
        assert!(
            categories.contains(&"sightline"),
            "must catch ridge-blocked sightline, got {categories:?}"
        );
        assert!(
            categories.contains(&"pad_flatness"),
            "must catch sloped pad, got {categories:?}"
        );
        assert!(
            categories.contains(&"pad_flood"),
            "must catch flooded pad, got {categories:?}"
        );

        let cave_check = &broken_audit.cave_checks[0];
        assert!(!cave_check.ok);
        assert!(
            cave_check.min_headroom_m < 2.2,
            "pinched cave headroom should be < 2.2 m, got {}",
            cave_check.min_headroom_m
        );
        let pinch_loc = cave_check.worst_location.expect("pinched cave location");
        assert!(
            pinch_loc[0].abs() < 3.5 && (pinch_loc[2] + 24.0).abs() < 0.5,
            "pinch location should point to center pinch around [0, 10, -24], got {pinch_loc:?}"
        );

        assert!(
            !broken_audit.violation_points().is_empty(),
            "audit violations should yield 2D overlay coordinates"
        );
    }
}
