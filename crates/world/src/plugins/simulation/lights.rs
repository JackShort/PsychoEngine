//! Optional additive local light lists from fixed-tick simulation channels.
//! The wire format has no Rust layout or pointer dependency. A successful
//! publish replaces this owner's list. An empty publish retires all entries.
use super::*;
pub const GRANT: &str = "lights.write";
pub const VERSION: u32 = wire::LIGHT_VERSION;
pub const MAX_LIGHTS: usize = wire::LIGHT_CAPACITY as usize;
pub const STRIDE: usize = std::mem::size_of::<Point>();
const _: () = assert!(STRIDE == 64);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Stream {
    pub version: u32,
    pub channel: String,
    pub capacity: u32,
}

pub use super::wire::PointLight as Point;

impl Stream {
    pub(super) fn validate(
        &self,
        spec: &Simulation,
        manifest: &Manifest,
        providers: &providers::Providers,
    ) -> Result<()> {
        let Some(channel) = spec.channels.get(&self.channel) else {
            return Err("simulation.lights requires a declared publication channel".into());
        };
        if self.version != VERSION
            || !(1..=MAX_LIGHTS as u32).contains(&self.capacity)
            || channel.max_bytes != self.capacity * STRIDE as u32
        {
            return Err(
                "simulation.lights v1 requires capacity 1–16 and maxBytes = capacity × 64".into(),
            );
        }
        if !manifest.imports.contains("psy_v2.publish") || !manifest.capabilities.contains(GRANT) {
            return Err("simulation.lights requires psy_v2.publish and lights.write".into());
        }
        if providers
            .atmosphere
            .as_ref()
            .is_some_and(|a| a.channel == self.channel)
        {
            return Err("lights and atmosphere require separate channels".into());
        }
        Ok(())
    }
    /// Validate before a staged tick can commit, and check restored data
    /// again when reading an untrusted recording in the renderer.
    pub fn decode(&self, data: &[u8]) -> Result<Vec<Point>> {
        if self.version != VERSION
            || !(1..=MAX_LIGHTS as u32).contains(&self.capacity)
            || data.len() % STRIDE != 0
            || data.len() / STRIDE > self.capacity as usize
        {
            return Err(
                "expected complete 64-byte v1 light records within the declared capacity".into(),
            );
        }
        let mut rows = Vec::with_capacity(data.len() / STRIDE);
        for (index, bytes) in data.chunks_exact(STRIDE).enumerate() {
            let word = |k: usize| u32::from_le_bytes(bytes[k * 4..k * 4 + 4].try_into().unwrap());
            let f = |k| f32::from_bits(word(k));
            let xyz = |k: usize| [f(k), f(k + 1), f(k + 2)];
            let lamp = Point {
                id: word(0),
                priority: word(1),
                scattering: f(2),
                reserved: word(3),
                position: xyz(4),
                radius: f(7),
                previous: xyz(8),
                previous_lumens: f(11),
                color: xyz(12),
                lumens: f(15),
            };
            let bad = |why: &str| format!("simulation.lights row {index}: {why}");
            if lamp.id == 0 || rows.iter().any(|r: &Point| r.id == lamp.id) {
                return Err(bad("expected a unique nonzero local id"));
            }
            if lamp.reserved != 0 {
                return Err(bad("reserved word must be zero"));
            }
            if lamp
                .position
                .iter()
                .chain(&lamp.previous)
                .any(|x| !(-10000.0..=10000.).contains(x))
            {
                return Err(bad("invalid previous or current position"));
            }
            if lamp.color.iter().any(|x| !(0.0..=1.).contains(x)) {
                return Err(bad("linear RGB must lie in [0,1]"));
            }
            if !(0.1..=100.).contains(&lamp.radius)
                || !(0.0..=4.).contains(&lamp.scattering)
                || [lamp.lumens, lamp.previous_lumens]
                    .iter()
                    .any(|x| !(0.0..=200000.).contains(x))
            {
                return Err(bad("invalid radius, scattering or luminous flux"));
            }
            rows.push(lamp);
        }
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> [u32; 16] {
        let mut v = [0u32; 16];
        v[0] = 52;
        v[1] = 4;
        v[7] = 2.0_f32.to_bits();
        v[12] = 0.25_f32.to_bits();
        v[15] = 256.0_f32.to_bits();
        v
    }
    #[test]
    fn v1_rows_are_whole_bounded_and_finite() {
        let stream = Stream {
            version: 1,
            capacity: 2,
            channel: "lamps".into(),
        };
        let encode = |row: [u32; 16]| {
            row.into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>()
        };
        let a = encode(sample());
        assert_eq!(stream.decode(&[]).unwrap().len(), 0);
        let row = stream.decode(&a).unwrap()[0];
        assert_eq!(
            (row.id, row.radius, row.color[0], row.lumens),
            (52, 2., 0.25, 256.)
        );
        assert!(stream.decode(&a[..63]).is_err());
        assert!(stream.decode(&a.repeat(2)).unwrap_err().contains("unique"));
        let mut b = sample();
        b[0] = 53;
        let pair = [a.clone(), encode(b)].concat();
        assert_eq!(stream.decode(&pair).unwrap().len(), 2);
        assert!(stream.decode(&pair.repeat(2)).is_err());
        for (k, bits) in [
            (0, 0),
            (3, 1),
            (7, 0),
            (15, 200001.0_f32.to_bits()),
            (11, (-1.0_f32).to_bits()),
            (12, 1.01_f32.to_bits()),
        ] {
            let mut x = sample();
            x[k] = bits;
            assert!(stream.decode(&encode(x)).is_err());
        }
        for k in (2..16).filter(|&k| k != 3) {
            let mut x = sample();
            x[k] = f32::NAN.to_bits();
            assert!(stream.decode(&encode(x)).is_err());
        }
    }
}
