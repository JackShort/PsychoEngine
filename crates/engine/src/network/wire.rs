//! Reliable, ordered byte channels. The loopback adapter uses a virtual
//! transport clock and a per-direction sequence to reproduce impairments.
//! The HTTP adapter carries the same proposals and frame deltas as JSON.
use super::*;

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Impairment {
    pub latency: u32,
    pub jitter: u32,
    pub loss: f64,
    pub retry: u32,
    pub seed: u32,
}
impl Default for Impairment {
    fn default() -> Self {
        Self {
            latency: 0,
            jitter: 0,
            loss: 0.,
            retry: 6,
            seed: 1,
        }
    }
}
impl Impairment {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.latency <= 240
                && self.jitter <= 240
                && (0.0..=1.).contains(&self.loss)
                && (1..=120).contains(&self.retry),
            "use latency and jitter of 0–240 ticks, loss in [0,1], and retry of 1–120 ticks"
        );
        Ok(())
    }
}

#[derive(Default, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Counts {
    pub transmissions: u64,
    pub sent_bytes: u64,
    pub dropped: u64,
    pub retried: u64,
    pub delivered: u64,
    pub received_bytes: u64,
    pub max_latency: u32,
}

struct Packet {
    data: Vec<u8>,
    id: u32,
    start: u32,
    at: u32,
    attempt: u32,
    dropped: bool,
}
pub(super) struct Channel {
    pub link: Impairment,
    direction: &'static str,
    client: String,
    salt: u32,
    number: u32,
    queue: VecDeque<Packet>,
    capacity: usize,
    pub stats: Counts,
}
pub(super) trait Transport {
    fn send(&mut self, now: u32, extra: u32, data: Vec<u8>, log: &mut Trace) -> Result<()>;
    fn receive(&mut self, now: u32, log: &mut Trace) -> Option<Vec<u8>>;
    fn pending(&self) -> usize;
}
impl Channel {
    pub fn new(client: &str, direction: &'static str, link: Impairment, seed: u32) -> Self {
        let salt =
            u32::from_str_radix(&world::fingerprint(&(seed, client, direction))[..8], 16).unwrap();
        Self {
            link,
            direction,
            client: client.to_owned(),
            salt,
            number: 0,
            queue: VecDeque::new(),
            capacity: 0,
            stats: Counts::default(),
        }
    }
    fn transmit(&mut self, now: u32, extra: u32, p: &mut Packet, log: &mut Trace) {
        let link = self.link;
        let seed = world::mix(link.seed ^ self.salt ^ world::mix(p.id) ^ world::mix(p.attempt));
        let jitter =
            (world::mix(seed ^ 0xeb4573) % (2 * link.jitter + 1)) as i32 - link.jitter as i32;
        let delay = link.latency.saturating_add_signed(jitter) + extra;
        p.dropped = (seed as f64) < link.loss * 4294967296.;
        p.at = now + if p.dropped { delay + link.retry } else { delay };
        self.stats.sent_bytes += p.data.len() as u64;
        self.stats.transmissions += 1;
        self.stats.dropped += p.dropped as u64;
        self.stats.retried += u64::from(p.attempt > 0);
        log.note(
            "traffic",
            &self.client,
            json!({"direction":self.direction,"packet":p.id,
            "bytes":p.data.len(),"wireTick":now,"attempt":p.attempt+1,"at":p.at,
            "action":if p.dropped{"drop"}else if p.attempt>0{"retry"}else{"send"}}),
        );
        p.attempt += 1;
    }
    pub fn available(&self) -> bool {
        self.queue.len() < 256 && self.capacity < 8 * 1024 * 1024
    }
    pub fn counters(&self) -> Value {
        let mut info = json!(self.stats);
        info["pending"] = json!(self.pending());
        info["queuedBytes"] = json!(self.capacity);
        info
    }
}
impl Transport for Channel {
    fn send(&mut self, now: u32, extra: u32, data: Vec<u8>, log: &mut Trace) -> Result<()> {
        ensure!(
            self.available(),
            "peer channel full, reconnect to fetch a baseline"
        );
        ensure!(
            data.len() <= 4 * 1024 * 1024,
            "replication packet exceeds 4 MiB"
        );
        self.number += 1;
        let mut p = Packet {
            data,
            id: self.number,
            start: now,
            at: now,
            attempt: 0,
            dropped: false,
        };
        self.transmit(now, extra, &mut p, log);
        self.capacity += p.data.len();
        self.queue.push_back(p);
        Ok(())
    }
    fn receive(&mut self, now: u32, log: &mut Trace) -> Option<Vec<u8>> {
        if self.queue.front()?.at > now {
            return None;
        }
        let mut p = self.queue.pop_front()?;
        if p.dropped {
            self.transmit(now, 0, &mut p, log);
            self.queue.push_front(p);
            return None;
        }
        self.stats.delivered += 1;
        self.stats.received_bytes += p.data.len() as u64;
        self.stats.max_latency = self.stats.max_latency.max(now - p.start);
        self.capacity -= p.data.len();
        log.note(
            "traffic",
            &self.client,
            json!({"direction":self.direction,"packet":p.id,
            "bytes":p.data.len(),"wireTick":now,"latency":now-p.start,"action":"receive"}),
        );
        Some(p.data)
    }
    fn pending(&self) -> usize {
        self.queue.len()
    }
}
