//! One storage binding holds a bounded upload of active target weights and
//! immutable displacement blocks for every resident LOD. A shape is shared
//! across instances, while interpolation and history are per placement.
use super::*;

pub(super) struct Shapes {
    low: MorphSpan,
    high: Option<MorphSpan>,
    ranges: Vec<Bounds>,
    /// Per target, how far it stretches or compresses each of skin's four
    /// wrinkle regions. Empty when the piece has no wrinkle maps.
    wrinkles: Vec<[f32; 4]>,
}
impl Shapes {
    pub(super) fn new(span: &MorphSpan, stream: &Stream, wrinkles: Vec<[f32; 4]>) -> Box<Self> {
        debug_assert!(wrinkles.is_empty() || wrinkles.len() == span.scales.len());
        let mut shapes = Box::new(Self {
            low: span.clone(),
            high: None,
            ranges: vec![Bounds::default(); span.scales.len()],
            wrinkles,
        });
        shapes.include(span, stream);
        shapes
    }

    fn include(&mut self, span: &MorphSpan, stream: &Stream) {
        for (t, range) in self.ranges.iter_mut().enumerate() {
            let block = span.target(t);
            if block.is_empty() {
                // Include the neutral extent even when the other LOD moves.
                range.add(Vec3::ZERO);
            }
            for delta in &stream.deltas[block] {
                range.add(delta.displacement(span.scales[t]));
            }
        }
    }

    pub(super) fn install(
        &mut self,
        span: &MorphSpan,
        stream: &Stream,
        vertices: u32,
        deltas: u32,
    ) {
        self.include(span, stream);
        self.high = Some(span.shifted(vertices, deltas));
    }

    pub(super) fn span(&self, high: bool) -> &MorphSpan {
        if high {
            self.high.as_ref().expect("installed morph LOD")
        } else {
            &self.low
        }
    }

    /// Each wrinkle region's weight under these target weights, clamped to
    /// -1..1 and packed as four signed bytes: stretched above zero,
    /// compressed below. Match `wrinkled` in main.wgsl.
    pub(super) fn wrinkle(&self, weights: &[f32]) -> u32 {
        let mut sum = [0f32; 4];
        for (&w, regions) in weights.iter().zip(&self.wrinkles) {
            for (s, r) in sum.iter_mut().zip(regions) {
                *s += w * r;
            }
        }
        let byte = |v: f32| ((v.clamp(-1., 1.) * 127.).round() as i8) as u8 as u32;
        sum.iter().enumerate().fold(0, |word, (i, &v)| word | byte(v) << (8 * i))
    }

    /// The signed Minkowski sum encloses every possible weighted vertex.
    /// Including both resident levels prevents culling and page oscillation.
    pub(super) fn offset(&self, weights: &[f32]) -> Bounds {
        let mut lo = Vec3::ZERO;
        let mut hi = Vec3::ZERO;
        for (&w, b) in weights.iter().zip(&self.ranges) {
            if w == 0. {
                continue;
            }
            let a = b.lo * w;
            let z = b.hi * w;
            lo += a.min(z);
            hi += a.max(z);
        }
        Bounds { lo, hi }
    }
}
impl Bounds {
    pub(super) fn displaced(self, offset: Option<Self>) -> Self {
        if let Some(d) = offset {
            Self {
                lo: self.lo + d.lo,
                hi: self.hi + d.hi,
            }
        } else {
            self
        }
    }
}

pub(super) struct MorphRows {
    pub rows: Vec<[u32; 4]>,
    pub capacity: usize,
}
impl MorphRows {
    pub(super) fn new(catalog: &Catalog) -> Self {
        let capacity = catalog.morph_rows();
        Self {
            capacity,
            rows: Vec::with_capacity(capacity),
        }
    }
    pub(super) fn size(&self, deltas: usize) -> usize {
        self.capacity * 16 + deltas * std::mem::size_of::<MorphDelta>()
    }
    /// The header's last word holds skin's wrinkle region weights; see
    /// `Shapes::wrinkle`.
    pub(super) fn append(&mut self, span: &MorphSpan, current: &[f32], previous: &[f32], wrinkle: u32) -> u32 {
        let at = self.rows.len();
        debug_assert_eq!(span.scales.len(), current.len());
        debug_assert_eq!(current.len(), previous.len());
        for (i, (&now, &old)) in current.iter().zip(previous).enumerate() {
            if now == 0. && old == 0. {
                continue;
            }
            let block = span.target(i);
            // A driven wrinkle region still needs its header on a stationary piece.
            if block.is_empty() && wrinkle == 0 {
                continue;
            }
            if self.rows.len() == at {
                self.rows.push([span.vertex, 0, span.vertices, wrinkle]);
            }
            if block.is_empty() {
                continue;
            }
            self.rows[at][1] += 1;
            let first = self.size(block.start) / 4;
            self.rows.push([
                first as u32,
                span.scales[i].to_bits(),
                now.to_bits(),
                old.to_bits(),
            ]);
        }
        debug_assert!(self.rows.len() <= self.capacity);
        if self.rows.len() == at {
            0
        } else {
            ((at + 1) as u32) << 8
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_blocks_keep_history_bounds_and_wrinkle_only_rows() {
        let low = MorphSpan {
            vertex: 3, vertices: 1, first: 0, scales: vec![1.; 3],
            blocks: vec![None, Some(0), None],
        };
        let high = MorphSpan {
            blocks: vec![Some(0), None, None],
            ..low.clone()
        };
        let stream = Stream {
            deltas: vec![MorphDelta::pack(Vec3::X, Vec3::ZERO, 1.)],
            ..Default::default()
        };
        let mut shape = Shapes::new(&low, &stream, vec![]);
        let still = shape.offset(&[1., 0., 0.]);
        assert_eq!((still.lo, still.hi), (Vec3::ZERO, Vec3::ZERO));
        shape.install(&high, &stream, 10, 5);
        let range = shape.offset(&[1., 0., 0.]);
        assert_eq!((range.lo, range.hi), (Vec3::ZERO, Vec3::X));
        let mut rows = MorphRows { rows: vec![], capacity: 9 };
        let idle = [0.; 3];
        // First target changes no vertices in low but has a skin wrinkle.
        assert_eq!(rows.append(&low, &[1., 0., 0.], &idle, 0), 0);
        assert_eq!(rows.append(&low, &[1., 0., 0.], &idle, 42), 1 << 8);
        assert_eq!(rows.rows, [[3, 0, 1, 42]]);
        // High target zero lives after five resident GPU deltas. History
        // still reads it while the current frame is returning to neutral.
        assert_eq!(rows.append(shape.span(true), &idle, &[0.5, 1., 0.], 0), 2 << 8);
        assert_eq!(rows.rows[1], [13, 1, 1, 0]);
        assert_eq!(rows.rows[2], [9 * 4 + 5 * 3, 1f32.to_bits(), 0, 0.5f32.to_bits()]);
    }

    #[test]
    fn wrinkle_weights_ride_in_the_last_word_of_the_morph_header() {
        let span = MorphSpan { vertex: 4, vertices: 2, first: 0, scales: vec![1.; 2], blocks: vec![] };
        let stream = Stream { deltas: vec![MorphDelta::default(); 4], ..Default::default() };
        let shapes = Shapes::new(&span, &stream, vec![[1., 0., 0., 0.5], [0., -1., 0., 0.5]]);
        // Half of the first and all of the second, clamped to one.
        let word = shapes.wrinkle(&[0.5, 1.]);
        assert_eq!(word.to_le_bytes(), [64, (-127i8) as u8, 0, 95]);
        assert_eq!(shapes.wrinkle(&[4., 0.]).to_le_bytes(), [127, 0, 0, 127]);
        let mut rows = MorphRows { rows: vec![], capacity: 8 };
        assert_eq!(rows.append(&span, &[0.5, 1.], &[0., 0.], word), 1 << 8);
        assert_eq!(rows.rows[0], [4, 2, 2, word]);
        // A piece without wrinkle maps holds none, and no weight, no row.
        assert_eq!(Shapes::new(&span, &stream, vec![]).wrinkle(&[1., 1.]), 0);
        assert_eq!(rows.append(&span, &[0., 0.], &[0., 0.], word), 0);
    }
}
