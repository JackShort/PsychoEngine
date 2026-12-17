//! Source-time speech. Sampling touches no more than the two bracketing pages.
//! Manual timing, spectral analysis and amplitude remain independently selectable.
use crate::{geometry::*, *};
const VOICE: u32 = key("Dialogue");
const TRACK: u32 = key("Utterance");
const PAGE: u32 = key("SpeechPage");
type Rows = [V4; 4];
fn read<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, VOICE, k)
}
fn put<T: psy::Words>(id: u32, k: &str, v: T) {
    write(id, VOICE, k, &v)
}
fn choose(id: u32, line: u32, request: u32, allowed: u32) -> (u32, u32) {
    let available = component::<u32>(line, TRACK, "quality");
    let mask = read::<u32>(id, "channels");
    let mut reason = 0;
    for level in (1..=request).rev() {
        let bit = 1 << (level - 1);
        if available & bit == 0 {
            reason |= 1;
            continue;
        }
        if allowed & bit == 0 {
            reason |= 2;
            continue;
        }
        let required = match level {
            3 => 15,
            2 => 9,
            _ => 1,
        };
        if mask & required != required {
            reason |= 4;
            continue;
        }
        if level == 1 {
            reason |= 8
        }
        return (level, reason);
    }
    (0, reason | 16)
}
fn request(id: u32, k: u32) -> u32 {
    let now = psy::frame().tick;
    if read::<u32>(id, "requested") == 0 {
        return 1;
    }
    if k == key("line") {
        let line = param("line");
        let level = param("quality");
        let allowed = param("allowed");
        if choose(id, line, level, allowed).0 == 0 {
            return 2;
        }
        put(id, "line", line);
        put(id, "requested", level);
        put(id, "allowed", allowed);
        put(id, "source", param::<f32>("source"));
        put(id, "speed", param::<f32>("speed"));
        put(id, "pause", 0u32);
        put(id, "start", now);
    } else if k == key("transport") {
        let seconds = param::<f32>("source");
        if seconds >= 0. {
            put(id, "source", seconds)
        }
        put(id, "speed", param::<f32>("speed"));
        put(id, "pause", param::<u32>("pause"));
        put(id, "start", now);
    } else if k == key("gaze") {
        put(id, "aim", param::<V3>("aim"));
        put(id, "headWeight", param::<f32>("headWeight"));
    } else if k == key("expression") {
        put(id, "mood", param::<V4>("mood"));
        put(id, "blink", param::<f32>("blink"));
    } else {
        let i = param::<u32>("channel") as usize;
        let mut direct = read::<Rows>(id, "overrides");
        let mut values = read::<Rows>(id, "values");
        direct[i] = [
            (now & 0xffffff) as f32,
            param::<u32>("ticks") as f32,
            param::<u32>("fadeTicks") as f32,
            param::<u32>("mask") as f32,
        ];
        values[i] = param("value");
        put(id, "overrides", direct);
        put(id, "values", values)
    }
    0
}

pub fn command(k: u32) -> bool {
    if [
        key("line"),
        key("transport"),
        key("gaze"),
        key("expression"),
        key("direct"),
    ]
    .contains(&k)
    {
        let code = request(param("actor"), k);
        output("accepted", (code == 0) as u32);
        output("code", code);
        return true;
    }
    if k != key("face") {
        return false;
    }
    let id = param("actor");
    output("found", (read::<u32>(id, "requested") != 0) as u32);
    for field in [
        "requested",
        "delivered",
        "reason",
        "cue",
        "frame",
        "sourceTick",
        "active",
        "on",
        "instance",
        "generation",
        "revision",
        "sourceRate",
        "frames",
        "audioFlags",
        "sampleRemainder",
        "sample",
    ] {
        output(field, read::<u32>(id, field))
    }
    for field in ["source", "confidence"] {
        output(field, read::<f32>(id, field))
    }
    for field in ["mouth", "expression", "eyes", "gesture"] {
        output(field, read::<V4>(id, field))
    }
    output("focus", read::<V3>(id, "focus"));
    true
}
// Cache only the last two samples on the current simulation tick. A cast
// sharing a source time reuses them. A seek, loop or changed line must read
// the new source, including a second page when a pair spans its edge.
#[derive(Default)]
struct Window {
    line: u32,
    ids: [u32; 2],
    pages: usize,
    first: usize,
    last: usize,
    rows: [Rows; 2],
}
impl Window {
    fn pair(&mut self, line: u32, first: usize, last: usize) -> Option<[Rows; 2]> {
        if line == 0 || last >= 8192 || !(first..=first + 1).contains(&last) {
            return None;
        }
        if self.line == line && self.first == first && self.last == last {
            return Some(self.rows);
        }
        let page = first / 64;
        let count = last / 64 + 1 - page;
        // Reuse the directory read across unsynchronized voices in the
        // same section. The enclosing update exits on the first failed read.
        let ids = &mut self.ids[..count];
        if self.line != line || self.first / 64 != page || self.pages < count {
            if !psy::get_range(line, TRACK, key("pages"), psy::RANGE_ENTITY, page, ids)
                || ids.contains(&0)
            {
                return None;
            }
            self.pages = count;
        }
        let read_rows = |id, start, data: &mut [V4]| {
            psy::get_range(id, PAGE, key("frames"), psy::RANGE_VEC4, start, data)
        };
        let offset = 4 * (first % 64);
        // A complete sample consists of four adjacent vec4 lanes, even if
        // the requested output uses only the amplitude or the authored mouth.
        if count == 1 {
            let lanes = self.rows.as_flattened_mut();
            if !read_rows(ids[0], offset, &mut lanes[..4 * (last - first + 1)]) {
                return None;
            }
            if first == last {
                self.rows[1] = self.rows[0];
            }
        } else if !read_rows(ids[0], offset, &mut self.rows[0])
            || !read_rows(ids[1], 0, &mut self.rows[1])
        {
            return None;
        }
        self.line = line;
        self.first = first;
        self.last = last;
        Some(self.rows)
    }
    fn solve(&mut self, id: u32, tick: u32, seed: u32) -> Option<()> {
        let line = read(id, "line");
        let requested = read(id, "requested");
        let allowed = read(id, "allowed");
        let (level, mut reason) = choose(id, line, requested, allowed);
        let rate = component::<u32>(line, TRACK, "fps") as f32;
        let size = component::<u32>(line, TRACK, "size") as usize;
        let mut time = read::<f32>(id, "source");
        let previous = read::<u32>(id, "sourceTick");
        let instance = read::<u32>(id, "instance");
        let duration = size.saturating_sub(1) as f32 / rate.max(1.);
        let mut playing = true;
        if instance != 0 {
            let voice = psy::sound_cursor(instance).unwrap_or_default();
            put(id, "sample", voice.source_sample);
            put(id, "sourceRate", voice.source_rate);
            put(id, "sampleRemainder", voice.sample_remainder);
            put(id, "frames", voice.frames);
            put(id, "generation", voice.generation);
            put(id, "revision", voice.revision);
            put(id, "audioFlags", voice.flags);
            if voice.source_rate == 0 || voice.tick != tick {
                reason |= 32;
                playing = false;
            } else {
                time = ((voice.source_sample as f64 + voice.sample_remainder as f64 / 60000000.)
                    / voice.source_rate as f64) as f32;
                playing = voice.flags & 3 != 0;
            }
        } else {
            if previous > 0
                && tick != read::<u32>(id, "start")
                && read::<u32>(id, "manual") == 0
                && read::<u32>(id, "pause") == 0
            {
                time += read::<f32>(id, "speed") / 60.
            }
            if read::<u32>(id, "loop") != 0 && duration > 0. {
                time %= duration
            }
            put(id, "sample", (time * 48000.) as u32);
            put(id, "sourceRate", 48000u32);
        }
        let active = playing && time <= duration && level != 0 && size > 0;
        time = time.min(86400.);
        let index = (time * rate) as usize;
        let mut cue = 0u32;
        let mut confidence = 0.;
        let mut mouth = [0.; 4];
        let mut gesture = [0.; 4];
        if active {
            let i = index.min(size - 1);
            let [a, b] = self.pair(line, i, (i + 1).min(size - 1))?;
            let t = saturate(time * rate - i as f32);
            let meta = lerp(a[2], b[2], t);
            cue = if t < 0.5 { a[2][2] } else { b[2][2] } as u32;
            mouth = match level {
                1 => [saturate(meta[0]), 0., 0., 0.],
                2 => lerp(a[0], b[0], t),
                _ => {
                    confidence = meta[1];
                    gesture = lerp(a[3], b[3], t);
                    lerp(a[1], b[1], t)
                }
            };
            if level != 2 {
                cue = 0
            }
        }

        let mut face = Face {
            focus: read(id, "focus"),
            mouth: read(id, "mouth"),
            eyes: read(id, "eyes"),
            expression: read(id, "expression"),
        };
        let mut mood = read::<V4>(id, "mood");
        mood[1] = (mood[1] + gesture[0]).clamp(-1., 1.);
        face.drive(
            tick,
            seed ^ id,
            read(id, "aim"),
            mood,
            read::<u32>(id, "autoBlink") != 0,
            read(id, "blink"),
            mouth,
            previous == 0,
        );
        let weight = read::<f32>(id, "headWeight");
        let aim = normalized(lerp(FORWARD, face.focus, weight), FORWARD);
        gesture[2] += 0.018 * wave(tick as f32 / 171.);
        gesture[3] += 0.012 * wave(tick as f32 / 101.);
        let values: Rows = read(id, "values");
        let direct: Rows = read(id, "overrides");
        let mut fields = [mouth, face.expression, face.eyes, gesture];
        let mut channels = 0u32;
        let mask = read::<u32>(id, "channels");
        for i in 0..4 {
            let [start, span, fade, lanes] = direct[i];
            let elapsed = (tick.wrapping_sub(start as u32) & 0xffffff) as f32;
            let gain = if elapsed < span {
                1.
            } else if fade > 0. {
                1. - smooth((elapsed - span) / fade)
            } else {
                0.
            };
            for k in 0..4 {
                let index = 1 << (i * 4 + k);
                if mask & index == 0 {
                    fields[i][k] = 0.;
                    continue;
                }
                if gain > 0. && (lanes as u32) & (1 << k) != 0 {
                    fields[i][k] += gain * (values[i][k] - fields[i][k]);
                    channels |= index;
                }
            }
        }
        let seal = saturate(fields[0][3]);
        for j in 0..3 {
            fields[0][j] = saturate(fields[0][j]).min(1. - seal)
        }
        fields[0][3] = seal;
        put(id, "source", time);
        put(id, "sourceTick", tick);
        put(id, "cue", cue);
        put(id, "confidence", confidence);
        put(id, "active", active as u32);
        put(id, "frame", index as u32);
        put(id, "on", channels);
        put(id, "delivered", level);
        put(id, "reason", reason);
        put(id, "mouth", fields[0]);
        put(id, "expression", fields[1]);
        put(id, "eyes", fields[2]);
        put(id, "gesture", fields[3]);
        put(id, "focus", aim);
        Some(())
    }
}
pub fn update() -> i32 {
    let mut ids = [0u32; ACTORS + 1];
    let count = psy::members(VOICE, 0, &mut ids);
    if count > ACTORS {
        return 24;
    }
    if count == 0 {
        return 0;
    }
    let tick = psy::frame().tick;
    let seed = psy::seed();
    let mut window = Window::default();
    for &id in &ids[..count] {
        if window.solve(id, tick, seed).is_none() {
            return 25;
        }
    }
    0
}
