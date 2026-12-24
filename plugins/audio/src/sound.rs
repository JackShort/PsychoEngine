//! Frame coordinates are per sample frame on the 48 kHz edit clock. Marker
//! coordinates name samples, loop ends are exclusive boundaries.
use serde::{Deserialize, Serialize};
use world::Result;

pub type Frame = [f32; 2];
pub const CUES: usize = 4096;
pub const LOOPS: usize = 512;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub frame: usize,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Loop {
    pub start: usize,
    pub end: usize,
}

#[derive(Clone, Default, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct Marks {
    pub markers: Vec<Marker>,
    pub loops: Vec<Loop>,
}

pub fn scaled(x: usize, from: usize, to: usize) -> usize {
    ((x as u64 * to as u64 + (from / 2) as u64) / from as u64) as usize
}

impl Marks {
    pub fn validate(&mut self, n: usize) -> Result<()> {
        if self.markers.len() > CUES || self.loops.len() > LOOPS {
            return Err("marker or loop budget exceeded".into());
        }
        for m in &self.markers {
            if m.frame >= n
                || m.name.trim().is_empty()
                || m.name.len() > 96
                || m.name.chars().any(char::is_control)
            {
                return Err("invalid marker name or frame".into());
            }
        }
        for range in &self.loops {
            if range.end > n || range.end.saturating_sub(range.start) < 2 {
                return Err("invalid loop range".into());
            }
        }
        self.markers
            .sort_by(|a, b| a.frame.cmp(&b.frame).then_with(|| a.name.cmp(&b.name)));
        self.loops.sort_by_key(|l| (l.start, l.end));
        Ok(())
    }

    pub fn scale(&self, from: usize, to: usize) -> Self {
        let scale = |i| scaled(i, from, to);
        let markers = self
            .markers
            .iter()
            .map(|m| Marker {
                frame: scale(m.frame).min(to - 1),
                name: m.name.clone(),
            })
            .collect();
        let loops = self
            .loops
            .iter()
            .map(|r| Loop {
                start: scale(r.start),
                end: scale(r.end),
            })
            .filter(|l| l.end.saturating_sub(l.start) >= 2)
            .collect();
        Self { markers, loops }
    }

    pub fn slice(&self, start: usize, end: usize) -> Self {
        let markers = self
            .markers
            .iter()
            .filter(|m| m.frame >= start && m.frame < end)
            .map(|m| Marker {
                frame: m.frame - start,
                name: m.name.clone(),
            })
            .collect();
        let loops = self
            .loops
            .iter()
            .map(|l| Loop {
                start: l.start.saturating_sub(start),
                end: l.end.min(end).saturating_sub(start),
            })
            .filter(|l| l.end.saturating_sub(l.start) >= 2)
            .collect();
        Self { markers, loops }
    }

    pub fn extend(&mut self, other: &Self, at: usize) -> Result<()> {
        if self.markers.len() + other.markers.len() > CUES
            || self.loops.len() + other.loops.len() > LOOPS
        {
            return Err("merged marker or loop budget exceeded".into());
        }
        self.markers.extend(other.markers.iter().map(|m| Marker {
            frame: m.frame + at,
            name: m.name.clone(),
        }));
        self.loops.extend(other.loops.iter().map(|l| Loop {
            start: l.start + at,
            end: l.end + at,
        }));
        Ok(())
    }

    pub fn reverse(&mut self, frames: usize) {
        for m in &mut self.markers {
            m.frame = frames - 1 - m.frame;
        }
        for l in &mut self.loops {
            *l = Loop {
                start: frames - l.end,
                end: frames - l.start,
            };
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Clip {
    pub data: Vec<Frame>,
    pub marks: Marks,
}

impl Clip {
    pub fn new(data: Vec<Frame>, marks: Marks) -> Self {
        Self { data, marks }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn slice(&self, start: usize, end: usize) -> Self {
        Self::new(self.data[start..end].to_vec(), self.marks.slice(start, end))
    }

    pub fn check(&mut self, n: usize) -> Result<()> {
        if self.len() != n || self.data.is_empty() {
            return Err("edit length did not match plan".into());
        }
        self.marks.validate(n)?;
        // Keep headroom between edit nodes, including before compression and
        // normalization. Quantization and clipping happen only on delivery.
        if self
            .data
            .iter()
            .flatten()
            .any(|s| !s.is_finite() || s.abs() > 1.0e6)
        {
            return Err("nonfinite or excessive working level".into());
        }
        Ok(())
    }
}
