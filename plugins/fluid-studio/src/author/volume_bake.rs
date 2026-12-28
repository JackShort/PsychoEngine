//! The volume form of fluid.bake uses the same simulation cache as a film.
//! Its origin is the recipe's origin, not a point fitted to a projected image.
use super::*;
use crate::{
    order::{Range, Run},
    resample::Settings,
    sequence::Sequence,
};
use anyhow::anyhow;
use world::gas::{Gas, MAX_PACKED, MAX_RAW};

fn heat_range(a: &Value) -> Result<Option<[f32; 2]>> {
    let Some(raw) = a.get("heatRange") else {
        return Ok(None);
    };
    let [lo, hi]: [f32; 2] = serde_json::from_value(raw.clone())?;
    ensure!(
        a.get("volumeEdge").is_some() && 0. <= lo && lo < hi && hi <= 65504.,
        "heatRange requires volumeEdge and two increasing temperatures above ambient"
    );
    Ok(Some([lo, hi]))
}
pub(super) fn edge(a: &Value) -> Result<Option<u32>> {
    heat_range(a)?;
    if a.get("holdFrom").is_some() {
        ensure!(a.get("volumeEdge").is_some(), "holdFrom needs volumeEdge");
        a.int("holdFrom", 0)?;
    }
    if a.get("volumeEdge").is_none() {
        return Ok(None);
    }
    let edge = a.int("volumeEdge", 0)?;
    ensure!(
        matches!(edge, 24 | 32 | 48),
        "volumeEdge is 24, 32 or 48 voxels including the rim"
    );
    ensure!(
        ["size", "view", "hide", "light"]
            .iter()
            .all(|&key| a.get(key).is_none()),
        "size, view, hide and light apply only to films. A volume uses the lights and camera of the game"
    );
    Ok(Some(edge))
}
fn samples(plan: &Plan, fps: f32) -> (Vec<u32>, f32) {
    if plan.looped || plan.frames.len() < 2 {
        return (plan.frames.clone(), plan.seconds);
    }
    let Some((&start, &end)) = plan.frames.first().zip(plan.frames.last()) else {
        unreachable!()
    };
    let intervals = (plan.frames.len() - 1) as f32;
    let elapsed = (end - start) as f32;
    let frames = (0..plan.frames.len())
        .map(|n| {
            start
                + ((1. - (1. - n as f32 / intervals).powf(1. / plan.ease)) * elapsed).round() as u32
        })
        .collect();
    (frames, elapsed.max(1.) / fps)
}
// Match the clock of an existing effect, even when the first solver
// samples are empty. Repeat the first wanted pose until its simulated time
// instead of shifting every subsequent event forwards.
fn schedule(a: &Value, doc: &Doc, run: &Run, plan: &Plan) -> Result<(Vec<u32>, f32)> {
    if a.get("holdFrom").is_none() {
        return Ok(samples(plan, doc.fps));
    }
    let first = a.int("holdFrom", 0)?;
    let end = doc.frames();
    ensure!(
        !plan.looped && doc.repeat.is_none(),
        "holdFrom cannot be used with loops"
    );
    ensure!(
        first < end && run.limited.is_none(),
        "holdFrom needs a complete run and a frame before its end"
    );
    let count = a.int("frames", 64)?.min(end + 1);
    ensure!(count > 1, "a held volume needs two or more samples");
    let frames = (0..count)
        .map(|n| {
            let u = n as f32 / (count - 1) as f32;
            first.max(((1. - (1. - u).powf(1. / plan.ease)) * end as f32).round() as u32)
        })
        .collect();
    Ok((frames, end as f32 / doc.fps))
}

fn selection(run: &Run, frames: &[u32]) -> Result<Range> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for (k, &id) in frames.iter().enumerate() {
        if k > 0 && frames[k - 1] == id {
            continue;
        }
        let m = run
            .moments
            .iter()
            .find(|m| m.frame == id)
            .ok_or_else(|| anyhow!("simulation is missing frame {id}"))?;
        if let Some((a, b)) = m.whole.or(m.visible) {
            for i in 0..3 {
                lo[i] = lo[i].min(a[i]);
                hi[i] = hi[i].max(b[i]);
            }
        }
    }
    ensure!(lo[0].is_finite(), "no visible gas in this interval");
    Ok((lo, hi))
}
#[allow(clippy::too_many_arguments)]
pub(super) fn job(
    db: &Db,
    s: &Session,
    a: &Value,
    place: &tool::Place,
    doc: &Doc,
    run: &Run,
    plan: &Plan,
    wish: &Wish,
    edge: u32,
    watch: tool::Watch,
) -> Result<Value> {
    let (frames, seconds) = schedule(a, doc, run, plan)?;
    let bytes = frames.len() * 4 * (edge as usize).pow(3);
    ensure!(
        bytes <= MAX_RAW,
        "a gas sequence may use up to 32 MiB. At edge {edge} keep at most {} frames",
        MAX_RAW / (4 * (edge as usize).pow(3))
    );
    // A fixed simulation clock also fixes the spatial reference for all
    // sampling rates. Loop bounds include the whole period before thinning.
    let bounds = if plan.looped || a.get("holdFrom").is_some() {
        run.moments
            .iter()
            .filter_map(|m| m.whole.or(m.visible))
            .reduce(|a, b| {
                (
                    std::array::from_fn(|i| a.0[i].min(b.0[i])),
                    std::array::from_fn(|i| a.1[i].max(b.1[i])),
                )
            })
            .ok_or_else(|| anyhow!("no visible gas in this interval"))?
    } else {
        selection(run, &frames)?
    };
    let sequence = Sequence {
        frames: &frames,
        seconds,
        ease: plan.ease,
        looped: plan.looped,
        bounds,
        settings: Settings {
            heat: heat_range(a)?,
            follow: !plan.looped,
            ..Settings::new(edge, &doc.look, doc.air)
        },
    };
    let clip = tool::lattice(db, place, doc, &sequence, watch)?;
    let content = clip.encode().map_err(anyhow::Error::msg)?;
    ensure!(
        content.len() <= wish.bytes as usize,
        "volume needs {} bytes (maxBytes {}). Reduce frames or volumeEdge, or raise maxBytes up to {MAX_PACKED}",
        content.len(),
        wish.bytes
    );
    let gas = Gas {
        asset: wish.asset.clone(),
        ..Default::default()
    };
    let id = a.text("id")?;
    let report = json!({"fluid":id,"digest":run.digest,"info":clip.info,"frames":frames});
    let settings = json!({"volume":report});
    let source = json!({"uid":format!("{OP}:{id}"),"license":"MIT","seller":"this project"});
    for _ in 0..8 {
        let head = store::head(&db.sql, &s.branch)?;
        let request = json!({"base":head,"requestKey":format!("{}:{head}",world::fingerprint(a))});
        match db.edit(s,OP,&request,|p|{
       ensure!(p.assets.get(&wish.asset).is_none_or(|old|old.format=="volume"),"asset name already in use");
       surfaces::stage(&db.root,p,&wish.asset,&source,"volume",&content,&settings,&json!({}))?;
       if let Some(entity)=&wish.entity{
           if let Some(e)=p.scene.entities.iter_mut().find(|e|e.id==*entity){
               e.components.gas=Some(gas.clone());
               if let Some(at)=wish.position{e.components.transform.translation=at}
           }else{
               let at=wish.position.unwrap_or_default();
               p.scene.entities.push(serde_json::from_value(json!({"id":entity,"name":entity,"components":{"Transform":{"translation":at},"Gas":gas}}))?);
           }
       }
       Ok(json!({"asset":wish.asset,"bytes":content.len()}))
     }){
       Ok(edit)=>return Ok(json!({"id":id,"asset":wish.asset,"revision":edit["revision"],"volume":report,"gas":gas,"bytes":content.len(),"voxelBytes":bytes,"place":wish.position})),
       Err(_) if store::head(&db.sql,&s.branch)?!=head=>{}
       Err(e)=>return Err(e),
     }
    }
    bail!("the branch changed during the volume bake. Send the same request again")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gas_command_uses_its_own_asset_and_options() {
        let a = json!({"id":"smoke","volumeEdge":32});
        assert_eq!(edge(&a).unwrap(), Some(32));
        assert_eq!(target(&a).unwrap(), "smoke-volume");
        assert_eq!(target(&json!({"id":"smoke"})).unwrap(), "smoke-film");
        assert!(edge(&json!({"volumeEdge":17})).is_err());
        assert_eq!(
            heat_range(&json!({"volumeEdge":32,"heatRange":[440,1360]})).unwrap(),
            Some([440., 1360.])
        );
        assert!(edge(&json!({"heatRange":[440,1360]})).is_err());
        assert!(edge(&json!({"holdFrom":2})).is_err());
        assert!(edge(&json!({"volumeEdge":32,"holdFrom":-1})).is_err());
        for range in [
            json!([-1, 1]),
            json!([40]),
            json!([440, 440]),
            json!([480, 441]),
            json!([300, 66000]),
        ] {
            assert!(edge(&json!({"volumeEdge":32,"heatRange":range})).is_err())
        }
        assert!(edge(&json!({"volumeEdge":48,"view":[0,1,2]})).is_err());
    }
}
#[cfg(test)]
mod retained_handoff {
    use super::*;
    use crate::{author::lens, doc::Repeat, order::Moment};

    #[test]
    fn an_eased_volume_selects_solver_frames_and_keeps_their_world_bounds() {
        let mut doc = Doc {
            fps: 8.,
            seconds: 1.,
            ..Doc::default()
        };
        let mut run = Run::default();
        for frame in 0..8 {
            let visible = match frame {
                2..=5 => Some(([1.25, 0.75, -2.75], [1.75, 1.25, -2.25])),
                6 => Some(([2., 0.5, -3.], [3., 1.5, -2.])),
                _ => None,
            };
            let whole = match frame {
                2 => Some(([1., 0.5, -3.], [2., 1.5, -2.])),
                // Visible to the film planner but not sampled by the volume.
                5 => Some(([-9.; 3], [9.; 3])),
                _ => None,
            };
            run.moments.push(Moment {
                frame,
                visible,
                whole,
                bricks: 1,
                ..Moment::default()
            });
        }
        let plan = lens::plan(&doc, &run, 0., 0., Some(5), 2.).unwrap();
        assert_eq!(plan.frames, [2, 3, 4, 5, 6]);
        let (frames, seconds) = samples(&plan, doc.fps);
        assert_eq!(frames, [2, 3, 3, 4, 6]);
        assert_eq!(seconds, 0.5);
        let fixed = json!({"holdFrom":2,"frames":5});
        let complete = schedule(&fixed, &doc, &run, &plan).unwrap();
        assert_eq!(complete, (vec![2, 2, 2, 4, 8], 1.));
        assert!(schedule(&json!({"holdFrom":8}), &doc, &run, &plan).is_err());
        assert_eq!(
            selection(&run, &frames).unwrap(),
            ([1., 0.5, -3.], [3., 1.5, -2.])
        );
        assert!(selection(&run, &[0, 7]).is_err());
        assert!(selection(&run, &[2, 8]).is_err());

        // The last interval in a loop belongs to the wrap to frame zero.
        doc.repeat = Some(Repeat {
            seconds: 1.,
            blend: 0.25,
        });
        let looped = lens::plan(&doc, &run, 0., 0., Some(4), 2.).unwrap();
        assert!(looped.looped);
        assert_eq!(looped.ease, 1.);
        assert_eq!(samples(&looped, doc.fps), (vec![0, 2, 4, 6], 1.));
    }
}
