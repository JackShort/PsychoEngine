//! Lifetime analysis for same-format transient images. The source scene is
//! external to this pool. Its lifetime may span every pass and diagnostic read.
use super::Graph;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub resources: Vec<Resource>,
    pub order: Vec<String>,
    pub physical_count: usize,
    pub logical_bytes: u64,
    pub physical_bytes: u64,
    pub saved_bytes: u64,
    pub dedicated: bool,
}
#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Resource {
    pub logical: String,
    pub physical: usize,
    pub writer: usize,
    pub readers: Vec<usize>,
    pub last_use: usize,
    pub extent: [u32; 2],
    pub bytes: u64,
    pub format: &'static str,
    pub samples: u8,
}

impl Graph {
    /// The format and dimensions are identical for every screen pass. The
    /// existing graph contract requires earlier inputs. That establishes a
    /// stable topological order and keeps the last output the delivery root.
    pub fn schedule(&self, width: u32, height: u32) -> Plan {
        let n = self.passes.len();
        let bytes = u64::from(width)
            .saturating_mul(u64::from(height))
            .saturating_mul(8);
        let mut readers = BTreeMap::<&str, BTreeSet<usize>>::new();
        for (i, p) in self.passes.iter().enumerate() {
            for key in &p.inputs {
                readers.entry(key).or_default().insert(i);
            }
        }
        let mut live_until = Vec::<usize>::new();
        let mut resources = Vec::with_capacity(n);
        for (i, p) in self.passes.iter().enumerate() {
            let reads: Vec<usize> = readers
                .remove(p.output.as_str())
                .unwrap_or_default()
                .into_iter()
                .collect();
            // Never reclaim an input on its last reader. WebGPU forbids
            // simultaneous reads and writes to one texture subresource.
            let last = if i + 1 == n {
                n
            } else {
                reads.last().copied().unwrap_or(i)
            };
            let slot = if self.dedicated {
                None
            } else {
                live_until.iter().position(|end| *end < i)
            };
            let physical = slot.unwrap_or(live_until.len());
            if slot.is_some() {
                live_until[physical] = last
            } else {
                live_until.push(last)
            }
            resources.push(Resource {
                logical: p.output.clone(),
                physical,
                writer: i,
                readers: reads,
                last_use: last,
                extent: [width, height],
                bytes,
                format: "rgba16float",
                samples: 1,
            });
        }
        let logical_bytes = bytes.saturating_mul(n as u64);
        let physical_bytes = bytes.saturating_mul(live_until.len() as u64);
        Plan {
            resources,
            order: self.passes.iter().map(|p| p.id.clone()).collect(),
            physical_count: live_until.len(),
            logical_bytes,
            physical_bytes,
            saved_bytes: logical_bytes - physical_bytes,
            dedicated: self.dedicated,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn make(inputs: &[Vec<&str>]) -> Graph {
        let passes=inputs.iter().enumerate().map(|(i,r)|json!({"id":format!("pass{i}"),"inputs":r,"output":format!("out{i}"),"stage":"compute","source":"return p.color;"})).collect::<Vec<_>>();
        serde_json::from_value(json!({"version":1,"budget":{"width":100,"height":100,"bytes":160000,"operationsPerPixel":1024},"passes":passes})).unwrap()
    }
    #[test]
    fn ping_pong_excludes_still_live_inputs() {
        let mut g = make(&[vec!["scene"], vec!["out0"], vec!["out1"], vec!["out2"]]);
        let s = g.schedule(100, 100);
        assert_eq!(
            s.resources.iter().map(|v| v.physical).collect::<Vec<_>>(),
            vec![0, 1, 0, 1]
        );
        assert_eq!(s.saved_bytes, 160000);
        assert_eq!(s.resources.last().unwrap().last_use, 4);
        assert!(g.structure().is_ok());
        g.dedicated = true;
        assert_eq!(g.schedule(100, 100).physical_count, 4);
        assert!(g.structure().unwrap_err().contains("bytes"));
    }
    #[test]
    fn crossing_lifetimes_keep_all_three_textures() {
        let g = make(&[
            vec!["scene"],
            vec!["scene"],
            vec!["out1", "out0"],
            vec!["out2", "out0"],
        ]);
        let s = g.schedule(10, 10);
        assert_eq!(
            s.resources.iter().map(|r| r.physical).collect::<Vec<_>>(),
            vec![0, 1, 2, 1]
        );
        assert_eq!(s.resources[0].readers, vec![2, 3]);
        assert_eq!(s.physical_bytes, 2400);
        for a in &s.resources {
            for b in &s.resources {
                if a.writer < b.writer && a.physical == b.physical {
                    assert!(a.last_use < b.writer)
                }
            }
        }
    }
}
