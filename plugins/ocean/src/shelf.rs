//! Deterministic contact approximation to the GPU shoaling pass. Unlike a
//! framebuffer sample this is available before the solver applies any forces.
use crate::{Sample, Sea, bearing, psy, root, waves};

pub(crate) fn smooth(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn floor(packet: &Sea, p: [f32; 2], bed: psy::Surface) -> f32 {
    let level = packet[0][0];
    let mut y = if bed.ground == 0 {
        level - 10000.
    } else {
        bed.height
    };
    for rock in &packet[30..30 + packet[5][2] as usize] {
        let dx = p[0] - rock[0];
        let dz = p[1] - rock[1];
        let radius = rock[2].max(0.12);
        let rr = (dx * dx + dz * dz) / (radius * radius);
        if rr < 1.42 * 1.42 {
            let cap = rock[3] - (rock[3] - level).max(0.12) * rr;
            y = y.max(cap + (y - cap) * smooth(1., 1.42, root(rr)));
        }
    }
    y
}

pub fn contact(sea: &Sea, basis: &waves::Modes, x: f32, z: f32) -> (Sample, f32, bool) {
    let mut ground = [psy::Surface::default()];
    psy::surface(&[[x, z]], &mut ground);
    let level = sea[0][0];
    let shelf = sea[4][1] as u32 & 256 != 0;
    let outside = (x + 0.25).abs().max((z + 0.25).abs());
    let taper = if shelf {
        1. - smooth(57.5, 63.75, outside)
    } else {
        0.
    };
    let bottom = if taper > 0. {
        floor(sea, [x, z], ground[0])
    } else if ground[0].ground != 0 {
        ground[0].height
    } else {
        level - 10000.
    };
    let depth = level - bottom;
    if taper == 0. || depth >= 5. {
        let sample = waves::sample(basis, x, z);
        return (sample, bottom, sample.0 > bottom);
    }

    // Match the eight-step optical path in coast_force. The flash of foam,
    // currents induced by breaking and dry-front history are not authoritative.

    let d =
        |i: usize| 0.015 * sea[0][2] * sea[1][i] + sea[2][2] * sea[2][i] + sea[3][2] * sea[3][i];
    let [u, v, _] = bearing(d(0), d(1));
    let mut shift = 0.;
    if depth > -0.5 {
        let upwave: [[f32; 2]; 8] = core::array::from_fn(|i| {
            let s = (i as f32 + 0.5) * 1.75;
            [x - u * s, z - v * s]
        });
        let mut bed = [psy::Surface::default(); 8];
        psy::surface(&upwave, &mut bed);
        for i in 0..8 {
            let depth_i = level - floor(sea, upwave[i], bed[i]);
            let c = root((depth_i * 0.2).clamp(0.105, 1.));
            shift += 1.75 * (1. / c - 1.) * smooth(-0.05, 0.48, depth_i);
        }
        shift *= taper * (1. - smooth(3.6, 5., depth));
    }
    let (h, n, mut v3) = waves::sample(basis, x + u * shift, z + v * shift);
    let gain = 1. / root(root((depth * 0.2).clamp(0.105, 1.)));
    let incident = (h - level) * gain;
    let limit = 0.43 * depth.max(0.1) + 0.045;
    let mix = taper * (1. - smooth(4.2, 5., depth));
    let open = if shift == 0. {
        h
    } else if mix < 1. {
        waves::height(basis, x, z)
    } else {
        level
    };
    let mut height = open * (1. - mix) + mix * (level + incident.clamp(-1.12 * limit, limit));
    // Use a local tangent pressure model for shallow contacts. Scale the
    // horizontal orbital components only, leaving the prescribed flow alone.
    let g = 1. + mix * (gain - 1.);
    let ax = n[0] * g;
    let az = n[2] * g;
    let inv = 1. / root(ax * ax + az * az + n[1] * n[1]).max(1e-6);
    let normal = [ax * inv, n[1] * inv, az * inv];
    v3[1] *= g;
    for axis in [0usize, 2] {
        let flow = sea[1][2 + axis / 2];
        v3[axis] = flow + (v3[axis] - flow) * g;
    }
    if depth < -0.5 {
        height = height.min(bottom);
    }
    ((height, normal, v3), bottom, height > bottom)
}
