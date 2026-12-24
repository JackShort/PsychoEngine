//! Relief maps. Ambient occlusion, height, an anisotropy direction with its
//! strength, and a blend mask share one extra pair of a material, at a slot
//! of its own, so no shader samples another texture binding for them. The
//! material's `Layer` names that slot and the height range in metres.
//!
//! | Slice | R | G | B | A |
//! | --- | --- | --- | --- | --- |
//! | colour | occlusion, or skin's region 1 | blend mask, or skin's region 2 | 255, or skin's scattering | height, 255 at the top, or skin's region 3 |
//! | response | anisotropy X | anisotropy Y | anisotropy strength, or skin's region 4 | 255, or skin's cavity |
//!
//! Skin takes no occlusion, height, anisotropy or mask here: its occlusion
//! stays in its colour. Its relief map holds the scattering share and the
//! cavity, and the four regions its wrinkle maps cover, which the program
//! for skin and hair reads.
//!
//! The mask says where a second layer covers the material: none at 0, all at
//! 1. The material's `Layer` names that layer's slot, and its edge: how far
//! the height draws the second layer into the hollows first, and how sharp
//! the edge is.
//!
//! The shader squares colour channels as it reads them, so occlusion and the
//! mask are stored as square roots. Height and the response slice are linear,
//! and the height and fourth response channel travel without loss. The
//! anisotropy direction is a tangent-space vector stored as a normal map
//! stores one: 128 is zero.
use super::Layer;

/// Height range in the link word, in steps of a quarter millimetre.
pub const HEIGHT_STEP_M: f32 = 0.00025;
/// The most height range a link word holds: 255 steps.
pub const MAX_HEIGHT_M: f32 = 255. * HEIGHT_STEP_M;

/// One texel of a relief map: colour and response bytes. Occlusion, mask,
/// height and strength range from 0 to 1. `direction` is the anisotropy
/// direction in tangent space and need not be unit length.
pub fn texel(occlusion: f32, mask: f32, height: f32, direction: [f32; 2], strength: f32) -> ([u8; 4], [u8; 4]) {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    let signed = |v: f32| (v.clamp(-1., 1.) * 127. + 128.).round() as u8;
    let length = (direction[0] * direction[0] + direction[1] * direction[1]).sqrt();
    let unit = if length > 1e-6 { [direction[0] / length, direction[1] / length] } else { [1., 0.] };
    (
        [byte(occlusion.clamp(0., 1.).sqrt()), byte(mask.clamp(0., 1.).sqrt()), 255, byte(height)],
        [signed(unit[0]), signed(unit[1]), byte(strength), 255],
    )
}

/// Steps of a second layer's edge settings in the link entry.
pub const EDGE_STEPS: f32 = 15.;
/// `u32` words packed per material layer in the GPU relief link table.
pub const LINK_WORDS_PER_LAYER: usize = 2;
/// Bit 31 of word 1 marks a skin wrinkle-map link entry (stretched/compressed).
const SKIN_LINK_FLAG: u32 = 1 << 31;

/// Skin's own pair, in the colour's third channel and the response's
/// fourth: how far light scatters under the texel as a share of the
/// family's distance, stored as its square root like occlusion, and the
/// cavity that dims the highlight in pores and creases.
pub fn skin(scattering: f32, cavity: f32) -> (u8, u8) {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    (byte(scattering.clamp(0., 1.).sqrt()), byte(cavity))
}

/// Skin's four wrinkle regions, each 0 to 1, in the channels skin leaves
/// free: colour red and green as square roots, like occlusion and the mask,
/// colour alpha and response blue as they are. Match `wrinkled` in main.wgsl.
pub fn regions(color: &mut [u8; 4], response: &mut [u8; 4], r: [f32; 4]) {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    (color[0], color[1]) = (byte(r[0].clamp(0., 1.).sqrt()), byte(r[1].clamp(0., 1.).sqrt()));
    (color[3], response[2]) = (byte(r[2]), byte(r[3]));
}

/// Two `u32` link words the player keeps for a material slot. Match
/// `relief_link` in `main.wgsl`, `custom_gbuf.wgsl`, and `material_virtual.wgsl`:
///
/// - Word 0: low 16 bits = `(relief_slot + 1)` (`0` if none), high 16 bits =
///   `(second_layer_or_compressed + 1)` (`0` if none), supporting up to 65,534
///   material slots without 8-bit truncation.
/// - Word 1 (non-skin): low 8 bits = `height_steps (0..=255)`, bits `8..11` =
///   `edge_height (0..=15)`, bits `12..15` = `edge_sharpness (0..=15)`.
/// - Word 1 (skin, `stretched.is_some() || compressed.is_some()`): low 16 bits
///   = `(stretched + 1)` (`0` if none), bit 31 = `1`.
pub fn link(layer: &Layer) -> [u32; 2] {
    let Some(slot) = layer.relief else { return [0, 0] };
    let one = |s: Option<u32>| s.map_or(0, |s| (s + 1).min(0xffff));
    let relief = (slot + 1).min(0xffff);
    if layer.stretched.is_some() || layer.compressed.is_some() {
        return [
            relief | (one(layer.compressed) << 16),
            one(layer.stretched) | SKIN_LINK_FLAG,
        ];
    }
    let steps = layer.height.map_or(0, |h| (h / HEIGHT_STEP_M).round().clamp(0., 255.) as u32);
    let nibble = |v: f32| (v.clamp(0., 1.) * EDGE_STEPS).round() as u32;
    let (second_hi, edge_bits) = layer.layer.map_or((0, 0), |l| {
        let [height, sharpness] = layer.layer_edge.unwrap_or([0., 0.5]);
        ((l + 1).min(0xffff) << 16, (nibble(height) << 8) | (nibble(sharpness) << 12))
    });
    [relief | second_hi, steps | edge_bits]
}

/// Decodes the relief map slot from a packed link entry (inverse of [`link`]).
pub fn relief_slot(words: [u32; 2]) -> Option<u32> {
    (words[0] & 0xffff).checked_sub(1)
}

/// Decodes the secondary material layer slot from a non-skin packed link entry.
/// Matches `relief_link(slot)` decoding in `main.wgsl` and `material_virtual.wgsl`.
pub fn second_layer(words: [u32; 2]) -> Option<u32> {
    if words[1] & SKIN_LINK_FLAG != 0 {
        return None;
    }
    (words[0] >> 16).checked_sub(1)
}

/// Decodes the relief height range in metres from a non-skin packed link entry.
pub fn height_meters(words: [u32; 2]) -> f32 {
    if words[1] & SKIN_LINK_FLAG != 0 {
        return 0.0;
    }
    (words[1] & 255) as f32 * HEIGHT_STEP_M
}

/// Decodes the stretched skin wrinkle map slot from a skin packed link entry.
pub fn stretched_slot(words: [u32; 2]) -> Option<u32> {
    if words[1] & SKIN_LINK_FLAG == 0 {
        return None;
    }
    (words[1] & 0xffff).checked_sub(1)
}

/// Decodes the compressed skin wrinkle map slot from a skin packed link entry.
pub fn compressed_slot(words: [u32; 2]) -> Option<u32> {
    if words[1] & SKIN_LINK_FLAG == 0 {
        return None;
    }
    (words[0] >> 16).checked_sub(1)
}

/// Height-contrast blend weight matching `BlendMaskMode::Height` in `main.wgsl`:
/// recessed valleys (`height` near 0) fill before ridges (`height` near 1).
pub fn height_contrast_blend(drive: f32, height: f32, contrast: f32, height_bias: f32) -> f32 {
    let c = contrast.clamp(0., 1.);
    let edge = (1. - 0.96 * c).max(0.04);
    let raw = drive.clamp(0., 1.) + height_bias.clamp(-1., 1.) * 0.5 + (drive - height) * (0.5 + 0.5 * c);
    ((raw - 0.5) / edge + 0.5).clamp(0., 1.)
}

/// World-up normal slope mask matching `BlendMaskMode::Slope` in `main.wgsl`.
pub fn slope_blend(normal_y: f32, slope_bias: f32, slope_sharpness: f32) -> f32 {
    let slope_edge = (1. - 0.96 * slope_sharpness.clamp(0., 1.)).max(0.02);
    ((normal_y - slope_bias.clamp(-1., 1.)) / slope_edge + 0.5).clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn texels_store_square_roots_of_colour_channels_and_signed_directions() {
        let (color, response) = texel(0.25, 1., 0.5, [0., 2.], 0.6);
        assert_eq!(color, [128, 255, 255, 128]);
        assert_eq!(response, [128, 255, 153, 255]);
        // No direction reads as the tangent.
        assert_eq!(texel(1., 0., 1., [0., 0.], 0.).1[..2], [255, 128]);
    }
    #[test]
    fn the_link_word_holds_the_slot_and_height_in_quarter_millimetres() {
        let layer = |relief, height| Layer { relief, height, ..Default::default() };
        assert_eq!(link(&layer(None, Some(0.01))), [0, 0]);
        assert_eq!(link(&layer(Some(4), None)), [5, 0]);
        assert_eq!(link(&layer(Some(4), Some(0.012))), [5, 48]);
        assert_eq!(link(&layer(Some(127), Some(1.)))[1] & 255, 255);
        // Skin's pair: scattering as a square root, like occlusion.
        assert_eq!(skin(0.25, 0.5), (128, 128));
        assert_eq!(skin(2., -1.), (255, 0));
    }
    #[test]
    fn the_link_word_holds_a_second_layer_and_its_edge() {
        let base = Layer { relief: Some(4), height: Some(0.012), ..Default::default() };
        let second = Layer { layer: Some(9), layer_edge: Some([0.6, 1.]), ..base.clone() };
        assert_eq!(link(&second), [5 | (10 << 16), 48 | (9 << 8) | (15 << 12)]);
        // No relief map, no mask, so no second layer.
        assert_eq!(link(&Layer { relief: None, ..second.clone() }), [0, 0]);
        // Without its edge the layer follows the mask alone, half sharp.
        assert_eq!(link(&Layer { layer_edge: None, ..second })[1] >> 8, 8 << 4);
    }
    #[test]
    fn skin_holds_wrinkle_maps_in_its_word_and_regions_in_free_channels() {
        let skin = Layer { relief: Some(4), stretched: Some(6), ..Default::default() };
        assert_eq!(link(&skin), [5, 7 | SKIN_LINK_FLAG]);
        assert_eq!(link(&Layer { compressed: Some(9), ..skin.clone() }), [5 | (10 << 16), 7 | SKIN_LINK_FLAG]);
        assert_eq!(link(&Layer { stretched: None, compressed: Some(9), ..skin.clone() }), [5 | (10 << 16), SKIN_LINK_FLAG]);
        // Without a relief map there are no regions to lay them in.
        assert_eq!(link(&Layer { relief: None, ..skin }), [0, 0]);
        let (mut color, mut response) = texel(1., 0., 1., [0., 0.], 0.);
        regions(&mut color, &mut response, [0.25, 1., 0.5, 2.]);
        assert_eq!((color, response), ([128, 255, 255, 128], [255, 128, 255, 255]));
    }
    #[test]
    fn link_decoders_and_substrate_blend_helpers_match_shader_layout() {
        let l = Layer {
            relief: Some(4),
            height: Some(0.015),
            layer: Some(11),
            layer_edge: Some([0.5, 0.75]),
            ..Default::default()
        };
        let words = link(&l);
        assert_eq!(relief_slot(words), Some(4));
        assert_eq!(second_layer(words), Some(11));
        assert!((height_meters(words) - 0.015).abs() < 1e-6);
        assert_eq!(stretched_slot(words), None);
        assert_eq!(compressed_slot(words), None);
        assert_eq!(relief_slot([0, 0]), None);
        assert_eq!(second_layer([0, 0]), None);
        assert_eq!(height_meters([0, 0]), 0.0);

        // 16-bit slot indices above 255 round-trip without 8-bit truncation.
        let high = Layer {
            relief: Some(500),
            height: Some(0.02),
            layer: Some(2015),
            layer_edge: Some([0.25, 0.8]),
            ..Default::default()
        };
        let high_words = link(&high);
        assert_eq!(relief_slot(high_words), Some(500));
        assert_eq!(second_layer(high_words), Some(2015));
        assert!((height_meters(high_words) - 0.02).abs() < 1e-6);

        let high_skin = Layer {
            relief: Some(600),
            stretched: Some(1024),
            compressed: Some(2015),
            ..Default::default()
        };
        let skin_words = link(&high_skin);
        assert_eq!(relief_slot(skin_words), Some(600));
        assert_eq!(stretched_slot(skin_words), Some(1024));
        assert_eq!(compressed_slot(skin_words), Some(2015));
        assert_eq!(second_layer(skin_words), None);
        assert_eq!(height_meters(skin_words), 0.0);

        // Height-contrast favors hollows over peaks.
        assert!(height_contrast_blend(0.5, 0.1, 0.8, 0.0) > 0.85);
        assert!(height_contrast_blend(0.5, 0.9, 0.8, 0.0) < 0.15);
        // World-up slope separates horizontal tops from vertical walls.
        assert!(slope_blend(1.0, 0.5, 0.8) > 0.95);
        assert!(slope_blend(0.0, 0.5, 0.8) < 0.05);
    }
}
