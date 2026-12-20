//! Relief maps. Ambient occlusion, height, an anisotropy direction with its
//! strength, and a blend mask share one extra pair of a material, at a slot
//! of its own, so no shader samples another texture binding for them. The
//! material's `Layer` names that slot and the height range in metres.
//!
//! | Slice | R | G | B | A |
//! | --- | --- | --- | --- | --- |
//! | colour | occlusion | blend mask | 255, or skin's scattering | height, 255 at the top |
//! | response | anisotropy X | anisotropy Y | anisotropy strength | 255, or skin's cavity |
//!
//! Skin takes no occlusion, height, anisotropy or mask here: its occlusion
//! stays in its colour. Its relief map holds only the scattering share and
//! the cavity, which the program for skin and hair reads.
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

/// Steps of a second layer's edge settings in the link word.
pub const EDGE_STEPS: f32 = 15.;

/// The word the player keeps for a material slot: the relief slot plus one
/// in the low byte, zero for none, the height range in quarter millimetres
/// in the next byte, the second layer's slot plus one in the third, and its
/// edge's height and sharpness in the top two nibbles. Match `relief_link`
/// in main.wgsl.
/// Skin's own pair, in the colour's third channel and the response's
/// fourth: how far light scatters under the texel as a share of the
/// family's distance, stored as its square root like occlusion, and the
/// cavity that dims the highlight in pores and creases.
pub fn skin(scattering: f32, cavity: f32) -> (u8, u8) {
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    (byte(scattering.clamp(0., 1.).sqrt()), byte(cavity))
}

pub fn link(layer: &Layer) -> u32 {
    let Some(slot) = layer.relief else { return 0 };
    let steps = layer.height.map_or(0, |h| (h / HEIGHT_STEP_M).round().clamp(0., 255.) as u32);
    let nibble = |v: f32| (v.clamp(0., 1.) * EDGE_STEPS).round() as u32;
    let second = layer.layer.map_or(0, |l| {
        let [height, sharpness] = layer.layer_edge.unwrap_or([0., 0.5]);
        (l + 1).min(255) << 16 | nibble(height) << 24 | nibble(sharpness) << 28
    });
    (slot + 1).min(255) | steps << 8 | second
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
        assert_eq!(link(&layer(None, Some(0.01))), 0);
        assert_eq!(link(&layer(Some(4), None)), 5);
        assert_eq!(link(&layer(Some(4), Some(0.012))), 5 | 48 << 8);
        assert_eq!(link(&layer(Some(127), Some(1.))) >> 8, 255);
        // Skin's pair: scattering as a square root, like occlusion.
        assert_eq!(skin(0.25, 0.5), (128, 128));
        assert_eq!(skin(2., -1.), (255, 0));
    }
    #[test]
    fn the_link_word_holds_a_second_layer_and_its_edge() {
        let base = Layer { relief: Some(4), height: Some(0.012), ..Default::default() };
        let second = Layer { layer: Some(9), layer_edge: Some([0.6, 1.]), ..base.clone() };
        assert_eq!(link(&second), 5 | 48 << 8 | 10 << 16 | 9 << 24 | 15 << 28);
        // No relief map, no mask, so no second layer.
        assert_eq!(link(&Layer { relief: None, ..second.clone() }), 0);
        // Without its edge the layer follows the mask alone, half sharp.
        assert_eq!(link(&Layer { layer_edge: None, ..second }) >> 24, 8 << 4);
    }
}
