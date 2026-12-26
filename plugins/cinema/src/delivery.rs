//! Optional delivery encoding for completed cinema renders, delegating clip
//! encoding and validation to `engine::clip::encode_clip`.
use super::*;
use engine::clip::{ClipSpec, encode_clip};

pub(super) fn encode(db: &Db, id: &str, plan: &Plan, a: &Value) -> Result<Value> {
    encode_checked(db, id, plan, a, &mut || Ok(()), || Ok(()))
}

/// `watch` hears twice a second that the encoder still works. An error from it stops it.
pub(super) fn encode_checked(
    db: &Db,
    id: &str,
    plan: &Plan,
    a: &Value,
    watch: &mut dyn FnMut() -> Result<()>,
    active: impl FnOnce() -> Result<()>,
) -> Result<Value> {
    let s = &plan.settings;
    let fmt = a.text("format")?;
    ensure!(
        a.get("width").is_some() == a.get("height").is_some(),
        "set both width and height for a smaller viewing copy"
    );
    let width = a.int("width", s.width)?;
    let height = a.int("height", s.height)?;
    ensure!(
        width % 2 == 0
            && height % 2 == 0
            && (64..=s.width).contains(&width)
            && (64..=s.height).contains(&height),
        "use even movie dimensions of at least 64 without upscaling"
    );
    ensure!(
        width * s.height == height * s.width,
        "preserve the original aspect ratio for movie delivery"
    );
    let reduced = width != s.width;
    ensure!(matches!(fmt, "webm" | "mp4"), "choose webm or mp4");
    ensure!(
        s.has("png") && s.frames.len() == (s.range[1] - s.range[0]) as usize,
        "encode a complete, contiguous PNG sequence. Selected review images remain available"
    );
    let dir = plan::folder(db, id)?;
    let samples = plan.sequence.sample(s.range[1]) - plan.sequence.sample(s.range[0]);
    let name = if reduced {
        format!("delivery-{width}x{height}.{fmt}")
    } else {
        format!("delivery.{fmt}")
    };
    let dest = project::local(&dir, &name)?;
    let spec = ClipSpec {
        input_dir: &dir,
        format: fmt,
        adapter: a.opt("adapter"),
        width,
        height,
        source_width: s.width,
        source_height: s.height,
        frames: s.frames.len(),
        start: s.range[0],
        fps: plan.sequence.fps,
        audio_samples: s.has("wav").then_some(samples),
    };
    let mut report = encode_clip(db, &spec, &dest, &mut |_| watch(), active)?;
    report["sourceSize"] = json!([s.width, s.height]);
    report["downsampled"] = json!(reduced);
    report["plan"] = json!(id);
    report["build"] = json!(plan.build);
    report["path"] = json!(format!("{}/{name}", plan::root(id)));
    report["videoPath"] = json!(dest);
    if s.has("wav") {
        report["audioPath"] = json!(project::local(&dir, "mix.wav")?);
    }
    report["media"] = records::audit_file(&dir, &name)?;
    records::json_file(&dir, &format!("{name}.json"), &report)?;
    Ok(report)
}
