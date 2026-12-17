//! One storage binding holds a bounded upload of active target weights and
//! immutable displacement blocks for every resident LOD. A shape is shared
//! across instances, while interpolation and history are per placement.
use super::*;

pub(super) struct Shapes {
    low: MorphSpan,
    high: Option<MorphSpan>,
    ranges: Vec<Bounds>,
}
impl Shapes {
    pub(super) fn new(span: &MorphSpan, stream: &Stream) -> Box<Self> {
        let mut shapes = Box::new(Self {
            low: span.clone(),
            high: None,
            ranges: vec![Bounds::default(); span.scales.len()],
        });
        shapes.include(span, stream);
        shapes
    }

    fn include(&mut self, span: &MorphSpan, stream: &Stream) {
        for (t, range) in self.ranges.iter_mut().enumerate() {
            for delta in &stream.deltas[span.target(t)] {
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
    pub(super) fn append(&mut self, span: &MorphSpan, current: &[f32], previous: &[f32]) -> u32 {
        let at = self.rows.len();
        debug_assert_eq!(span.scales.len(), current.len());
        debug_assert_eq!(current.len(), previous.len());
        for (i, (&now, &old)) in current.iter().zip(previous).enumerate() {
            if now == 0. && old == 0. {
                continue;
            }
            if self.rows.len() == at {
                self.rows.push([span.vertex, 0, span.vertices, 0]);
            }
            self.rows[at][1] += 1;
            let first = self.size(span.target(i).start) / 4;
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
