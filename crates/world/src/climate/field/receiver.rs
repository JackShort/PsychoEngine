//! Public, immutable GPU projection. Buffer padding and unused rows are
//! always zero. Unselected lanes cannot expose publisher data to other guests.
use super::{Field, FieldCell, LIMIT, members};
use bytemuck::{Pod, Zeroable};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Receiver {
    size_mask: [u32; 4],
    lo_fade: [f32; 4],
    hi: [f32; 4],
    weather: [f32; 4],
    source: [f32; 4],
    cells: [[f32; 8]; LIMIT],
}

impl Receiver {
    /// Weather is the scripted wind, cloud coverage, rain and snow before
    /// applying the field at the eye. The primary source and ambient power
    /// have no precipitation or provider gain applied yet.
    pub fn new(field: Option<Field<'_>>, weather: [f32; 4], source: [f32; 4]) -> Self {
        let mut out = Self::zeroed();
        out.weather = weather;
        out.source = source;
        if let Some(field) = field {
            let h = field.header;
            out.size_mask = [h.size[0], h.size[1], h.size[2], h.mask];
            out.lo_fade = [h.min[0], h.min[1], h.min[2], h.fade];
            out.hi[..3].copy_from_slice(&h.max);
            let base = [
                1., 0., weather[0], weather[1], weather[2], weather[3], 1., 1.,
            ];
            for (dst, raw) in out
                .cells
                .iter_mut()
                .zip(field.cells.chunks_exact(super::CELL))
            {
                let c: FieldCell = bytemuck::pod_read_unaligned(raw);
                let values = members(c);
                *dst = std::array::from_fn(|i| {
                    if h.mask & (1 << i) != 0 {
                        values[i]
                    } else {
                        base[i]
                    }
                });
            }
        }
        out
    }
}
const _: () =
    assert!(size_of::<Receiver>() as u64 == crate::extension_gpu::illumination::ATMOSPHERE_BYTES);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::simulation::FieldHeader;
    #[test]
    fn public_lanes_and_unused_bytes() {
        let node = FieldCell {
            density: 2.,
            extinction: 0.2,
            wind: -5.,
            clouds: 0.8,
            rain: 0.9,
            snow: 0.3,
            direct: 0.,
            ambient: 2.,
        };
        let mut data = bytemuck::bytes_of(&FieldHeader {
            version: 1,
            size: [1, 1, 1],
            min: [-1., 0., 1.],
            mask: 0b01010101,
            max: [3., 4., 5.],
            fade: 0.25,
        })
        .to_vec();
        data.extend_from_slice(bytemuck::bytes_of(&node));
        let weather = [6., 0.125, 0.25, 0.5];
        let grid = Receiver::new(Field::decode(&data).unwrap(), weather, [0.; 4]);
        assert_eq!(grid.size_mask, [1, 1, 1, 85]);
        assert_eq!(grid.lo_fade, [-1., 0., 1., 0.25]);
        assert_eq!(grid.hi, [3., 4., 5., 0.]);
        assert_eq!(grid.cells[0], [2., 0., -5., 0.125, 0.9, 0.5, 0., 1.]);
        assert!(grid.cells[1..].iter().all(|v| *v == [0.; 8]));
        let blank = Receiver::new(None, weather, [1.; 4]);
        assert_eq!(blank.size_mask, [0; 4]);
        assert_eq!(blank.weather, weather);
        assert!(blank.cells.iter().all(|v| *v == [0.; 8]));
    }
}
