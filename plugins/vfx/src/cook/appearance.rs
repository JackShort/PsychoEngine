//! The displayed alpha and width are products. Attribute writes belong to
//! simulation, while appearance curves are applied after those writes.
use super::*;

/// Retain stage-qualified paths. A step ID may itself contain a period or
/// even be named "init", so the unqualified lastWriter is not reversible.
pub fn describe(s: &System, e: &Emitter, source: &Value) -> Value {
    let mut alpha = Inputs::default();
    let mut width = Inputs::default();
    let modules = &e.modules[..e.module_count as usize];
    let updates = source["update"].as_array().map_or(0, Vec::len);
    for (i, m) in modules[updates..].iter().enumerate() {
        let label = source["spawn"]["modules"][i]["id"].as_str().unwrap();
        let path = format!("spawn/modules/{label}");
        let writes = &s.modules[m.mode as usize]["writes"];
        alpha.track(writes, "tint", &path);
        width.track(writes, "size", &path);
    }
    for (i, m) in modules[..updates].iter().enumerate() {
        let label = source["update"][i]["id"].as_str().unwrap();
        let path = format!("update/{label}");
        match m.op {
            op::CUSTOM => {
                let writes = &s.modules[m.mode as usize]["writes"];
                alpha.track(writes, "tint", &path);
                width.track(writes, "size", &path);
            }
            op::OPACITY | op::COLOR => alpha.factors.push(path),
            op::SIZE => width.factors.push(path),
            // Temperature adjusts RGB. It cannot zero the alpha channel.
            _ => (),
        }
    }
    json!({
        "alpha": alpha.report("init/tint", e.tint[3]),
        "width": width.report("init/width", e.width),
    })
}

#[derive(Default)]
struct Inputs {
    writer: Option<String>,
    factors: Vec<String>,
}

impl Inputs {
    fn track(&mut self, writes: &Value, key: &str, path: &str) {
        if writes.as_array().into_iter().flatten().any(|name| name == key) {
            self.writer = Some(path.into());
        }
    }

    fn report(&self, source: &str, initial: f32) -> Value {
        let zero = self.writer.is_none() && initial == 0.;
        let first = if zero {
            source
        } else {
            self.writer.as_deref().or_else(|| self.factors.last().map(String::as_str)).unwrap_or(source)
        };
        json!({"source":source, "initial":initial, "writer":self.writer,
               "multipliers":self.factors, "zeroFromSource":zero, "inspect":first})
    }
}

#[cfg(all(test, feature = "author"))]
mod tests {
    use super::*;

    #[test]
    fn zero_initial_alpha_is_preserved_by_fade() -> Check<()> {
        let mut doc = assets::preset("waterfall")?;
        doc["emitters"][1]["init"]["tint"][3] = json!(0.);
        let sys = lower::compile(&doc)?;
        let alpha = &sys.info[1]["appearanceSources"]["alpha"];
        assert_eq!(alpha["zeroFromSource"], true);
        assert_eq!(alpha["inspect"], "init/tint");
        assert_eq!(alpha["multipliers"], json!(["update/fade"]));
        let report = observe::measure(&sys,&json!({"seconds":3,"params":{"flow":2}}))?;
        let cause = report["causes"].as_array().unwrap().iter().find(|r|r["rule"]=="opacity.zero").unwrap();
        assert_eq!(cause["path"], "emitters.spray.init.tint");
        assert_eq!(&cause["evidence"]["inputs"], alpha);
        let input = json!({"observed":{"emitters":{"spray":{"status":sim::ACCEPTED,"live":4,"opacity":0}}}});
        let r = explain::observed(&sys, &json!({}), &input)?;
        let f = r["findings"].as_array().unwrap().iter().find(|f| f["rule"]=="opacity.zero").unwrap();
        assert_eq!(f["path"], "emitters/spray/init/tint");
        assert_eq!(&f["evidence"]["inputs"], alpha);
        Ok(())
    }

    #[test]
    fn a_zero_life_curve_and_a_zero_width_have_distinct_sources() -> Check<()> {
        let mut doc = assets::preset("waterfall")?;
        let spray = &mut doc["emitters"][1];
        spray["init"]["width"] = json!(0.);
        spray["update"] = json!([
            {"id":"hide.alpha","type":"opacityOverLife","keys":[[0,0],[1,0]]},
            {"id":"blackbody","type":"temperatureOverLife","keys":[[0,5000],[1,3500]]},
            {"id":"grow","type":"sizeOverLife","keys":[[0,1],[1,3]]}
        ]);
        let sys = lower::compile(&doc)?;
        let info = &sys.info[1]["appearanceSources"];
        assert_eq!(info["alpha"]["inspect"], "update/hide.alpha");
        assert_eq!(info["alpha"]["zeroFromSource"], false);
        assert_eq!(info["alpha"]["multipliers"], json!(["update/hide.alpha"]));
        assert_eq!(info["width"]["inspect"], "init/width");
        assert_eq!(info["width"]["zeroFromSource"], true);
        Ok(())
    }
}
