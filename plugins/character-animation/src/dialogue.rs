//! Source-time speech tracks (`Utterance` + `SpeechPage` + `Dialogue`).
//!
//! Supports quality tier negotiation (1 = amplitude, 2 = authored visemes, 3 = full spectral
//! + gesture), cross-page 64-frame interpolation, eye/head/expression synthesis, and
//! 4-channel timed direct overrides with bilabial seal priority.

use crate::math::{FORWARD, V3, V4, fnv1a_32, lerp, normalized, saturate, smooth, wave};
use crate::schema::{
    DialogueComponent, MAX_UTTERANCE_FRAMES, SpeechPageComponent, UtteranceComponent,
};
use crate::speech::Face;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::Result;

type Rows = [V4; 4];

pub fn choose_quality(
    dlg: &DialogueComponent,
    utterances: &BTreeMap<String, UtteranceComponent>,
    line: Option<&str>,
    request: u32,
    allowed: u32,
) -> (u32, u32) {
    let available = line
        .and_then(|id| utterances.get(id))
        .map_or(0, |u| u.quality);
    let mask = dlg.channels;
    let mut reason = 0u32;
    for level in (1..=request).rev() {
        let bit = 1u32 << (level - 1);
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
            reason |= 8;
        }
        return (level, reason);
    }
    (0, reason | 16)
}

fn read_frame_pair(
    utterance: &UtteranceComponent,
    pages: &BTreeMap<String, SpeechPageComponent>,
    first: usize,
    last: usize,
) -> Option<[Rows; 2]> {
    if last >= MAX_UTTERANCE_FRAMES || !(first..=first + 1).contains(&last) {
        return None;
    }
    let single_large_page = utterance.pages.len() == 1
        && utterance.pages[0]
            .as_deref()
            .and_then(|id| pages.get(id))
            .is_some_and(|p| p.frames.len() > 256);
    let fetch_one = |idx: usize| -> Option<Rows> {
        let (page_idx, off) = if single_large_page {
            (0, 4 * idx)
        } else {
            (idx / 64, 4 * (idx % 64))
        };
        let page_id = utterance.pages.get(page_idx)?.as_deref()?;
        let page = pages.get(page_id)?;
        if off + 4 > page.frames.len() {
            return None;
        }
        let mut r = [[0.0; 4]; 4];
        r.copy_from_slice(&page.frames[off..off + 4]);
        Some(r)
    };
    let a = fetch_one(first)?;
    let b = if first == last { a } else { fetch_one(last)? };
    Some([a, b])
}

/// Advance all `Dialogue` components during `PrePhysics`.
pub fn update(
    tick: u32,
    seed: u32,
    utterances: &BTreeMap<String, UtteranceComponent>,
    pages: &BTreeMap<String, SpeechPageComponent>,
    dialogues: &mut BTreeMap<String, DialogueComponent>,
) -> Result<()> {
    for (id, dlg) in dialogues.iter_mut() {
        let line_id = dlg.line.as_deref();
        let (level, reason) = choose_quality(dlg, utterances, line_id, dlg.requested, dlg.allowed);
        let utt = line_id.and_then(|l| utterances.get(l));
        let rate = utt.map_or(0.0, |u| u.fps as f32);
        let size = utt.map_or(0usize, |u| u.size as usize);
        let mut time = dlg.source;
        let previous = dlg.source_tick;
        let duration = size.saturating_sub(1) as f32 / rate.max(1.0);

        // Native clock advancement (when no external audio cursor overrides it).
        if previous > 0 && tick != dlg.start && !dlg.manual && !dlg.pause {
            time += dlg.speed / world::HZ as f32;
        }
        if dlg.looping && duration > 0.0 {
            time %= duration;
        }
        dlg.sample = (time * 48_000.0) as u32;
        dlg.source_rate = 48_000;

        let active = time <= duration && level != 0 && size > 0;
        time = time.min(86_400.0);
        let index = (time * rate) as usize;
        let mut cue = 0u32;
        let mut confidence = 0.0f32;
        let mut mouth = [0.0f32; 4];
        let mut gesture = [0.0f32; 4];

        if active {
            let utt = utt.ok_or_else(|| format!("dialogue {id}: missing Utterance"))?;
            let i = index.min(size - 1);
            let [a, b] = read_frame_pair(utt, pages, i, (i + 1).min(size - 1)).ok_or_else(|| {
                format!("dialogue {id}: missing or truncated SpeechPage at frame {i}")
            })?;
            let t = saturate(time * rate - i as f32);
            let meta = lerp(a[2], b[2], t);
            cue = if t < 0.5 { a[2][2] } else { b[2][2] } as u32;
            mouth = match level {
                1 => [saturate(meta[0]), 0.0, 0.0, 0.0],
                2 => lerp(a[0], b[0], t),
                _ => {
                    confidence = meta[1];
                    gesture = lerp(a[3], b[3], t);
                    lerp(a[1], b[1], t)
                }
            };
            if level != 2 {
                cue = 0;
            }
        }

        let mut face = Face {
            focus: dlg.focus,
            mouth: dlg.mouth,
            eyes: dlg.eyes,
            expression: dlg.expression,
        };
        let mut mood = dlg.mood;
        mood[1] = (mood[1] + gesture[0]).clamp(-1.0, 1.0);
        let actor_key = fnv1a_32(id);
        face.drive(
            tick,
            seed ^ actor_key,
            dlg.aim,
            mood,
            dlg.auto_blink,
            dlg.blink,
            mouth,
            previous == 0,
        );
        let aim = normalized(lerp(FORWARD, face.focus, dlg.head_weight), FORWARD);
        gesture[2] += 0.018 * wave(tick as f32 / 171.0);
        gesture[3] += 0.012 * wave(tick as f32 / 101.0);

        let mut fields = [mouth, face.expression, face.eyes, gesture];
        let mut channels = 0u32;
        let mask = dlg.channels;
        for i in 0..4 {
            let [start, span, fade, lanes] = dlg.overrides[i];
            let elapsed = (tick.wrapping_sub(start as u32) & 0x00ff_ffff) as f32;
            let gain = if elapsed < span {
                1.0
            } else if fade > 0.0 {
                1.0 - smooth((elapsed - span) / fade)
            } else {
                0.0
            };
            for k in 0..4 {
                let bit = 1u32 << (i * 4 + k);
                if mask & bit == 0 {
                    fields[i][k] = 0.0;
                    continue;
                }
                if gain > 0.0 && (lanes as u32) & (1 << k) != 0 {
                    fields[i][k] += gain * (dlg.values[i][k] - fields[i][k]);
                    channels |= bit;
                }
            }
        }
        let seal = saturate(fields[0][3]);
        for j in 0..3 {
            fields[0][j] = saturate(fields[0][j]).min(1.0 - seal);
        }
        fields[0][3] = seal;

        dlg.source = time;
        dlg.source_tick = tick;
        dlg.cue = cue;
        dlg.confidence = confidence;
        dlg.active = active;
        dlg.frame = index as u32;
        dlg.on = channels;
        dlg.delivered = level;
        dlg.reason = reason;
        dlg.mouth = fields[0];
        dlg.expression = fields[1];
        dlg.eyes = fields[2];
        dlg.gesture = fields[3];
        dlg.focus = aim;
    }
    Ok(())
}

/// Handle Psychoscript commands: `line`, `transport`, `gaze`, `expression`, `direct`.
pub fn handle_command(
    method: &str,
    args: &Value,
    tick: u32,
    utterances: &BTreeMap<String, UtteranceComponent>,
    dialogues: &mut BTreeMap<String, DialogueComponent>,
) -> Result<Value> {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let Some(dlg) = dialogues.get_mut(actor) else {
        return Ok(json!({"accepted": false, "code": 1}));
    };
    if dlg.requested == 0 {
        return Ok(json!({"accepted": false, "code": 1}));
    }
    let code = match method {
        "line" => {
            let line = args.get("line").and_then(Value::as_str).map(str::to_owned);
            let level = args
                .get("quality")
                .and_then(Value::as_u64)
                .unwrap_or(dlg.requested as u64) as u32;
            let allowed = args
                .get("allowed")
                .and_then(Value::as_u64)
                .unwrap_or(7) as u32;
            let source = args.get("source").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let speed = args.get("speed").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            if !(1..=3).contains(&level)
                || allowed > 7
                || !source.is_finite()
                || !(0.0..=86_400.0).contains(&source)
                || !speed.is_finite()
                || !(0.0..=4.0).contains(&speed)
            {
                return Err(format!("character-animation.line: invalid arguments"));
            }
            if choose_quality(dlg, utterances, line.as_deref(), level, allowed).0 == 0 {
                2
            } else {
                dlg.line = line;
                dlg.requested = level;
                dlg.allowed = allowed;
                dlg.source = source;
                dlg.speed = speed;
                dlg.pause = false;
                dlg.start = tick;
                0
            }
        }
        "transport" => {
            let seconds = args.get("source").and_then(Value::as_f64).unwrap_or(-1.0) as f32;
            let speed = args.get("speed").and_then(Value::as_f64).unwrap_or(1.0) as f32;
            let pause = args.get("pause").and_then(Value::as_bool).unwrap_or(false);
            if !seconds.is_finite()
                || !(-1.0..=86_400.0).contains(&seconds)
                || !speed.is_finite()
                || !(0.0..=4.0).contains(&speed)
            {
                return Err("character-animation.transport: invalid arguments".into());
            }
            if seconds >= 0.0 {
                dlg.source = seconds;
            }
            dlg.speed = speed;
            dlg.pause = pause;
            dlg.start = tick;
            0
        }
        "gaze" => {
            let aim: V3 = match args.get("aim") {
                Some(v) => world::parse_json_value(v)
                    .map_err(|e| format!("character-animation.gaze.aim: {e}"))?,
                None => [0.0, 0.0, 1.0],
            };
            let head_weight = args
                .get("headWeight")
                .and_then(Value::as_f64)
                .unwrap_or(0.44) as f32;
            if !aim.iter().all(|x| x.is_finite() && x.abs() <= 10_000.0)
                || !head_weight.is_finite()
                || !(0.0..=1.0).contains(&head_weight)
            {
                return Err("character-animation.gaze: invalid aim or headWeight".into());
            }
            dlg.aim = aim;
            dlg.head_weight = head_weight;
            0
        }
        "expression" => {
            let mood: V4 = match args.get("mood") {
                Some(v) => world::parse_json_value(v)
                    .map_err(|e| format!("character-animation.expression.mood: {e}"))?,
                None => [0.0; 4],
            };
            let blink = args.get("blink").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            if !mood.iter().all(|x| x.is_finite() && (-1.0..=1.0).contains(x))
                || !blink.is_finite()
                || !(0.0..=1.0).contains(&blink)
            {
                return Err("character-animation.expression: invalid mood or blink".into());
            }
            dlg.mood = mood;
            dlg.blink = blink;
            0
        }
        "direct" => {
            let channel = args
                .get("channel")
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            let value: V4 = match args.get("value") {
                Some(v) => world::parse_json_value(v)
                    .map_err(|e| format!("character-animation.direct.value: {e}"))?,
                None => [0.0; 4],
            };
            let mask = args.get("mask").and_then(Value::as_u64).unwrap_or(15) as u32;
            let ticks = args.get("ticks").and_then(Value::as_u64).unwrap_or(1) as u32;
            let fade_ticks = args
                .get("fadeTicks")
                .and_then(Value::as_u64)
                .unwrap_or(6) as u32;
            if channel >= 4
                || !value
                    .iter()
                    .all(|x| x.is_finite() && (-1.0..=1.0).contains(x))
                || !(1..=15).contains(&mask)
                || !(1..=36_000).contains(&ticks)
                || fade_ticks > 600
            {
                return Err("character-animation.direct: invalid channel/value/mask/ticks".into());
            }
            dlg.overrides[channel] = [
                (tick & 0x00ff_ffff) as f32,
                ticks as f32,
                fade_ticks as f32,
                mask as f32,
            ];
            dlg.values[channel] = value;
            0
        }
        _ => return Err(format!("unknown dialogue command {method}")),
    };
    Ok(json!({"accepted": code == 0, "code": code}))
}

/// Handle Psychoscript `face` query.
pub fn query_face(args: &Value, dialogues: &BTreeMap<String, DialogueComponent>) -> Value {
    let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
    let Some(d) = dialogues.get(actor) else {
        let def = DialogueComponent::default();
        return json!({
            "found": false,
            "requested": 0,
            "delivered": 0,
            "reason": 0,
            "cue": 0,
            "frame": 0,
            "source": 0.0,
            "sourceTick": 0,
            "active": false,
            "instance": 0,
            "generation": 0,
            "revision": 0,
            "sourceRate": 0,
            "frames": 0,
            "audioFlags": 0,
            "sampleRemainder": 0,
            "sample": 0,
            "confidence": 0.0,
            "mouth": def.mouth,
            "expression": def.expression,
            "eyes": def.eyes,
            "focus": [0.0, 0.0, 0.0],
            "gesture": def.gesture,
            "on": 0,
        });
    };
    json!({
        "found": d.requested != 0,
        "requested": d.requested,
        "delivered": d.delivered,
        "reason": d.reason,
        "cue": d.cue,
        "frame": d.frame,
        "source": d.source,
        "sourceTick": d.source_tick,
        "active": d.active,
        "instance": d.instance,
        "generation": d.generation,
        "revision": d.revision,
        "sourceRate": d.source_rate,
        "frames": d.frames,
        "audioFlags": d.audio_flags,
        "sampleRemainder": d.sample_remainder,
        "sample": d.sample,
        "confidence": d.confidence,
        "mouth": d.mouth,
        "expression": d.expression,
        "eyes": d.eyes,
        "focus": d.focus,
        "gesture": d.gesture,
        "on": d.on,
    })
}
