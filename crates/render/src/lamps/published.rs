//! Resolve additive point sources once before any render pass. Scene
//! fixtures and film cues retain their indices. Reconstruct on every
//! presentation, including after seeks and checkpoint restores.
use super::*;
use std::cmp::Reverse;
use world::plugins::simulation::lights::{MAX_LIGHTS, Point, Stream};

struct Owner {
    id: String,
    stream: Stream,
    tick: Option<u32>,
}
struct Candidate {
    owner: usize,
    point: Point,
    lumens: f32,
    position: Vec3,
    slot: Option<usize>,
}
#[derive(Default)]
pub(super) struct Published {
    owners: Vec<Owner>,
    rows: Vec<Candidate>,
    pub(super) added: usize,
    available: usize,
    overridden: bool,
}
impl Published {
    pub(super) fn new(project: &Project) -> Self {
        let mut owners: Vec<_> = project
            .game
            .play
            .as_ref()
            .into_iter()
            .flat_map(|play| &play.plugins)
            .filter_map(|(id, plugin)| {
                Some(Owner {
                    id: id.clone(),
                    stream: plugin.manifest.simulation.as_ref()?.lights.clone()?,
                    tick: None,
                })
            })
            .collect();
        owners.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        Self {
            owners,
            ..Default::default()
        }
    }
    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.added = 0;
        self.available = 0;
        self.overridden = false;
    }
    pub(super) fn fill(
        &mut self,
        run: &world::Run,
        alpha: f32,
        overridden: bool,
        lights: &mut Vec<Radiance>,
    ) -> Result<(), String> {
        if self.owners.is_empty() {
            return Ok(());
        }
        for (owner, source) in self.owners.iter_mut().enumerate() {
            let channel = &source.stream.channel;
            source.tick = run.extension_publication_tick(&source.id, channel);
            let Some(bytes) = run.extension_channel(&source.id, channel) else {
                continue;
            };
            let rows = source
                .stream
                .decode(bytes)
                .map_err(|e| format!("{}.{}: {e}", source.id, channel))?;
            // A held publication has reached the end of its interval.
            // Reusing a prior alpha would rewind it with every game tick.
            let t = if source.tick == Some(run.state.tick) {
                alpha
            } else {
                1.
            };
            self.rows
                .extend(rows.into_iter().map(|point| Candidate::at(owner, point, t)));
        }
        self.resolve(overridden, lights);
        Ok(())
    }
    fn resolve(&mut self, overridden: bool, lights: &mut Vec<Radiance>) {
        self.overridden = overridden;
        self.available = if overridden {
            0
        } else {
            MAX_LIGHTS.min(crate::lighting::clusters::MAX_LAMPS.saturating_sub(lights.len()))
        };
        self.rows
            .sort_unstable_by_key(|row| (Reverse(row.point.priority), row.owner, row.point.id));
        for row in &mut self.rows {
            if self.added >= self.available {
                break;
            }
            if row.dark() {
                continue;
            }
            row.slot = Some(lights.len());
            lights.push(Radiance::point(
                row.position,
                row.point.radius,
                Vec3::from_array(row.point.color),
                row.lumens,
                row.point.scattering,
            ));
            self.added += 1;
        }
    }
    pub(super) fn annotate(&self, i: usize, value: &mut Value) {
        if let Some(r) = self.rows.iter().find(|r| r.slot == Some(i)) {
            let owner = &self.owners[r.owner];
            value["plugin"] = json!(owner.id);
            value["lightId"] = json!(r.point.id);
            value["priority"] = json!(r.point.priority);
            value["publishedTick"] = json!(owner.tick);
            value["lumens"] = json!(r.lumens);
        }
    }
    pub(super) fn report(&self, omitted: &[u32], partial: &[u32]) -> Value {
        if self.owners.is_empty() {
            return Value::Null;
        }
        let mut visible = 0;
        let sources: Vec<_> = self
            .owners
            .iter()
            .map(|o| {
                json!({"plugin":o.id,"channel":o.stream.channel,
            "capacity":o.stream.capacity,"publishedTick":o.tick})
            })
            .collect();
        let rows:Vec<_>=self.rows.iter().map(|r|{
            let reason=match r.slot {
                None if self.overridden=>"override",
                None if r.dark()=>"unlit",
                None=>"capacity",
                Some(s) if omitted.contains(&(s as u32))=>"tileLimit",
                Some(s) if partial.contains(&(s as u32))=>{visible+=1;"partial"},
                Some(_)=>{visible+=1;"admitted"}
            };
            json!({"plugin":self.owners[r.owner].id,"lightId":r.point.id,"priority":r.point.priority,
                "lumens":r.lumens,"index":r.slot,"status":reason})
        }).collect();
        json!({"version":1,"sources":sources,"limit":MAX_LIGHTS,"available":self.available,
            "published":rows.len(),"admitted":self.added,"tiled":visible,"rows":rows})
    }
}
impl Candidate {
    fn at(owner: usize, point: Point, t: f32) -> Self {
        let start = Vec3::from_array(point.previous);
        let end = Vec3::from_array(point.position);
        let (position, lumens) = if t >= 1. {
            (end, point.lumens)
        } else if t <= 0. {
            (start, point.previous_lumens)
        } else {
            (
                start.lerp(end, t),
                point.previous_lumens * (1. - t) + point.lumens * t,
            )
        };
        Self {
            owner,
            point,
            position,
            lumens,
            slot: None,
        }
    }
    fn dark(&self) -> bool {
        self.lumens <= 0. || self.point.color == [0.; 3]
    }
}
impl Lamps {
    pub(crate) fn presented(
        &mut self,
        run: &world::Run,
        alpha: f32,
        operations: &[Cue],
    ) -> Result<&[Radiance], String> {
        self.direct(operations)?;
        self.published
            .fill(run, alpha, self.overridden, &mut self.current)?;
        Ok(&self.current)
    }
    pub(crate) fn published_report(&self, omitted: &[u32], partial: &[u32]) -> Value {
        self.published.report(omitted, partial)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(owner: usize, id: u32, priority: u32, t: f32) -> Candidate {
        Candidate::at(
            owner,
            Point {
                id,
                priority,
                position: [3., 0., 0.],
                previous: [-1., 0., 0.],
                radius: 5.,
                color: [0.8, 0.5, 0.25],
                lumens: 2000.,
                previous_lumens: 0.,
                scattering: 0.25,
                reserved: 0,
            },
            t,
        )
    }
    fn streams() -> Published {
        let owners = ["amber", "bronze"].map(|name| Owner {
            id: name.to_string(),
            tick: Some(7),
            stream: Stream {
                version: 1,
                channel: "lamps".into(),
                capacity: 16,
            },
        });
        Published {
            owners: owners.into(),
            ..Default::default()
        }
    }
    #[test]
    fn deterministic_priority_and_tile_diagnostics() {
        let mut pub_lights = streams();
        pub_lights.rows = vec![
            row(1, 2, 1, 1.),
            row(0, 7, 1, 0.25),
            row(1, 3, 2, 0.),
            row(1, 4, 2, 0.5),
            row(0, 3, 1, 1.),
        ];
        let mut lights = vec![Radiance::default(); 253];
        pub_lights.resolve(false, &mut lights);
        assert_eq!(lights.len(), 256);
        assert_eq!(lights[252], Radiance::default());
        assert_eq!(lights[253].pos_radius, [1., 0., 0., 5.]);
        assert_eq!(lights[253].color_watts, [0.8, 0.5, 0.25, 1000. * 0.0159]);
        assert_eq!(lights[253].cone, [0., 0.25, 0., 0.]);
        assert_eq!(lights[254].pos_radius, [3., 0., 0., 5.]);
        assert_eq!(lights[255].pos_radius, [0., 0., 0., 5.]);
        let data = pub_lights.report(&[255], &[253]);
        let rows = data["rows"].as_array().unwrap();
        assert_eq!(data["admitted"], 3);
        assert_eq!(data["tiled"], 2);
        let statuses: Vec<_> = rows.iter().map(|x| x["status"].as_str().unwrap()).collect();
        assert_eq!(
            statuses,
            ["unlit", "partial", "admitted", "tileLimit", "capacity"]
        );
        let ids: Vec<_> = rows
            .iter()
            .map(|x| x["lightId"].as_u64().unwrap())
            .collect();
        assert_eq!(ids, [3, 4, 3, 7, 2]);
        let mut first = json!({});
        pub_lights.annotate(253, &mut first);
        assert_eq!(first["plugin"], "bronze");
        assert_eq!(first["publishedTick"], 7);
    }
    #[test]
    fn capped_even_in_empty_scenes_and_suppressed_by_explicit_overrides() {
        let mut streams = streams();
        let mut lights = Vec::new();
        for overridden in [false, true] {
            lights.clear();
            streams.clear();
            for owner in (0..=1).rev() {
                for id in (1..=16).rev() {
                    streams.rows.push(row(owner, id, 0, 1.));
                }
            }
            streams.resolve(overridden, &mut lights);
            let s = streams.report(&[], &[]);
            assert_eq!(lights.len(), if overridden { 0 } else { 16 });
            assert_eq!(
                s["rows"][0]["status"],
                if overridden { "override" } else { "admitted" }
            );
            assert_eq!(
                s["rows"][16]["status"],
                if overridden { "override" } else { "capacity" }
            );
            assert_eq!(s["rows"][15]["plugin"], "amber");
        }
    }
    #[test]
    fn additive_tail_keeps_film_ownership_and_labels() {
        let mut lamps = Lamps {
            sources: vec![],
            current: vec![],
            overridden: false,
            film_names: vec![],
            published: streams(),
        };
        lamps
            .direct(&[Cue::Add {
                id: "fill".into(),
                position: [0.; 3],
                linear_rgb: [1.; 3],
                lumens: 50.,
                radius: 4.,
                scattering: 0.,
                spot: None,
            }])
            .unwrap();
        lamps.published.rows.push(row(0, 1, 4, 1.));
        lamps.published.resolve(false, &mut lamps.current);
        assert_eq!(lamps.film_slots(&[0]).collect::<Vec<_>>(), ["fill"]);
        assert_eq!(lamps.film_slots(&[1]).count(), 0);
        let r = lamps.report();
        assert_eq!(r[0]["filmLight"], "fill");
        assert_eq!(r[1]["lightId"], 1);
        assert!(r[0].get("lightId").is_none() && r[1].get("filmLight").is_none());
    }
}
