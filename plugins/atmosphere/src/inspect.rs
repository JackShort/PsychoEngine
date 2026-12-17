//! Snapshot-only queries. Pagination cursors are ordinals in the current
//! committed version, never raw memory offsets.
use super::*;
fn page(found: bool, k: u32, tick: u32, next: u32, more: bool) {
    out("found", found as u32);
    out("id", k);
    out("tick", tick);
    out("next", next);
    out("more", more as u32)
}
impl State {
    fn sample(&self, batch: bool) {
        out("tick", self.tick);
        out("active", self.active);
        let mut v = [Reading::default(); 4];
        if batch {
            let x: [Vec3; 4] = arg("points");
            let n = uint("size");
            for j in 0..n as usize {
                v[j] = self.evaluate(x[j], false)
            }
            out("size", n);
        } else {
            v[0] = self.evaluate(vec3("point"), false);
            out("scriptWind", self.baseline()[0]);
            out("version", self.revision);
            out("seed", self.seed());
            out("unsupported", UNSUPPORTED);
        }
        macro_rules! item {
            ($name:literal,$member:ident) => {
                if batch {
                    out($name, core::array::from_fn::<_, 4, _>(|j| v[j].$member))
                } else {
                    out($name, v[0].$member)
                }
            };
        }
        item!("mean", mean);
        item!("gust", gust);
        item!("flow", flow);
        item!("wind", wind);
        item!("windAvailable", vector);
        item!("rain", rain);
        item!("snow", snow);
        item!("hail", hail);
        item!("coverage", coverage);
        item!("density", density);
        item!("extinction", extinction);
        item!("direct", direct);
        item!("ambient", ambient);
        item!("cloud", cloud);
        item!("shadow", shadow);
        item!("wetness", wet);
        item!("standing", standing);
        item!("snowCover", cover);
        item!("surfaceAvailable", surface);
        item!("sheltered", sheltered);
        item!("clipped", clipped);
    }
    fn status(&self) {
        let n = self.resolution;
        let span = xyz(self.p[1]);
        let spacing: Vec3 = core::array::from_fn(|a| {
            if n[a] <= 1 {
                0.
            } else {
                span[a] / (n[a] - 1) as f32
            }
        });
        out("tick", self.tick);
        out("active", self.active);
        out("published", self.published * self.active);
        out("regions", self.n[0].saturating_sub(1));
        out("clouds", self.n[1]);
        out("surfaces", self.n[2]);
        out("events", self.n[3]);
        out("cells", self.cells());
        out("seed", self.seed());
        out("version", self.revision);
        out("mask", self.mask * self.active);
        out("effects", self.p[3][0] as u32);
        out("layers", self.p[3][3] as u32);
        out("rebuilds", self.rebuilds);
        out("windAxis", self.axis);
        out("flashGain", self.p[3][1]);
        out("resolution", n.map(|i| i as f32));
        out("requested", self.requested.map(|i| i as f32));
        out("center", xyz(self.p[0]));
        out("span", span);
        out("spacing", spacing);
        out("fade", self.p[5][3]);
        out("clipped", self.clipped * self.active);
        out("script", self.baseline());
        out("unsupported", UNSUPPORTED);
        out("owner", key("atmosphere"));
    }
    fn budget(&self) {
        out("tick", self.tick);
        out("steps", self.steps);
        out("cells", self.cells());
        out("updates", self.updates);
        out("work", self.work);
        out("hostCalls", self.calls);
        out("climateBytes", 48 * self.active + 32 * self.cells());
        out("stormBytes", 4096 * self.active);
        out("travelBytes", self.travel_len * 16);
        out("lightBytes", self.light_count * 64);
        out("rebuilds", self.rebuilds);
        out("rendererCostAvailable", 0u32);
        out("limited", (self.resolution != self.requested) as u32);
        out(
            "activeTransitions",
            self.transitions.iter().filter(|t| t.field != 0).count() as u32,
        );
    }
    fn inspect(&self, g: usize, profile: bool) {
        let k = uint("id");
        let i = if k == 0 {
            uint("cursor") as usize
        } else {
            self.find(g, k).unwrap_or(CAP + 1)
        };
        let found = i < self.n[g] as usize;
        let mut empty = [[0.; 4]; 13];
        if g == REGION {
            empty[3][3] = 1.
        } else if g == SURFACE {
            empty[2][3] = 1.
        }
        let r = if found {
            &self.p[at(g, i)..]
        } else {
            &empty[..]
        };
        let next = if found { i as u32 + 1 } else { self.n[g] };
        page(
            found,
            r[0][id_at(g)] as u32,
            self.tick,
            next,
            next < self.n[g],
        );
        if profile {
            out("authored", r[12][3] as u32);
            for d in PRECIP {
                d.inspect(if found && r[12][3] == 0. {
                    &self.p[12..]
                } else {
                    r
                })
            }
        } else {
            for d in FIELDS[g] {
                d.inspect(r)
            }
            if g == REGION {
                out("mask", r[0][2] as u32);
                out("seed", r[2][3] as u32);
                for d in FLOW {
                    d.inspect(r)
                }
            }
            if g == CLOUD {
                out("featureSeed", r[0][2] as u32);
                out("rebuilds", r[5][2] as u32)
            }
        }
    }
    fn events(&self) {
        let start = uint("from");
        let end = uint("to");
        let cursor = uint("cursor") as usize;
        let matches = |&j: &usize| {
            let t = self.p[at(EVENT, j) + 1][0] as u32;
            t >= start && t <= end
        };
        let mut all = (cursor..self.n[EVENT] as usize).filter(matches);
        let found = all.next();
        let more = all.next().is_some();
        let empty = [[0.; 4]; 5];
        let r = if let Some(i) = found {
            &self.p[at(EVENT, i)..]
        } else {
            &empty[..]
        };
        page(
            found.is_some(),
            r[0][3] as u32,
            r[1][0] as u32,
            found.map_or(self.n[EVENT], |i| i as u32 + 1),
            more,
        );
        out("point", xyz(r[0]));
        out("seed", r[1][1] as u32);
        out("height", r[1][2]);
        out("flash", r[1][3]);
        out("intensity", r[2][0]);
        out("attack", r[2][1] as u32);
        out("decay", r[2][2] as u32);
        out("thunderTick", r[2][3] as u32);
        out("branchId", r[3][0] as u32);
        out("flashId", r[3][1] as u32);
        out("soundId", r[3][2] as u32);
        out("cue", r[3][3] as u32);
        out("lightLumens", r[4][1]);
        out("lightRadius", r[4][2]);
        out("emittedLumens", r[4][3]);
    }
    fn branch(&self) {
        let k = uint("id");
        let found = self.find(EVENT, k);
        let mut seed = 0;
        let mut branch = 0;
        let mut tick = 0;
        if let Some(i) = found {
            let b = at(EVENT, i);
            seed = self.p[b + 4][0] as u32;
            tick = self.p[b + 1][0] as u32;
            branch = (hash(seed ^ uint("index")) & U24).max(1);
        }
        out("found", found.is_some() as u32);
        out("id", k);
        out("tick", tick);
        out("seed", seed);
        out("branchId", branch);
    }
    fn contribution(&self) {
        let x = vec3("point");
        let cursor = uint("cursor") as usize;
        let g = uint("kind") as usize - 1;
        let mut found = None;
        let mut more = false;
        let mut t = 0.;
        let mut cloud = 0.;
        let mut shadow = 0.;
        if self.active != 0 {
            for j in cursor..self.n[g] as usize {
                let b = at(g, j);
                let mut density = (0., 0.);
                let influence = match g {
                    REGION => weight(&self.p, b, x),
                    CLOUD => {
                        if self.p[b][3] > self.p[3][3] {
                            continue;
                        }
                        density = bank(&self.p, b, x, self.p[3][2]);
                        if density.0 <= 0. && density.1 <= 0. {
                            continue;
                        }
                        1.
                    }
                    _ => {
                        let r = &self.p[b..];
                        let p = local(sub(x, xyz(r[0])), r[2]);
                        if box_distance(p, xyz(r[1])) < 0. {
                            continue;
                        }
                        1.
                    }
                };
                if influence == 0. {
                    continue;
                }
                if found.is_some() {
                    more = true;
                    break;
                }
                t = influence;
                (cloud, shadow) = density;
                found = Some(j);
            }
        }
        let empty = [[0.; 4]; 13];
        let mut r = &empty[..];
        let mut surface = &empty[..];
        let mut velocity = [0.; 3];
        let mut seed = 0;
        if let Some(j) = found {
            let b = at(g, j);
            if g == REGION {
                r = &self.p[b..];
                velocity = scale(flow(&self.p, b, x), t);
                seed = r[2][3] as u32;
            } else if g == CLOUD {
                seed = self.p[b][2] as u32
            } else {
                surface = &self.p[b..]
            }
        }
        page(
            found.is_some(),
            found.map_or(0, |j| id(&self.p, g, j)),
            self.tick,
            found.map_or(self.n[g], |i| i as u32 + 1),
            more,
        );
        out("kind", g as u32 + 1);
        out("weight", t);
        out("mask", r[0][2] as u32);
        out("priority", r[0][3] as i32);
        out("flow", velocity);
        out("mean", xyz(r[4]));
        out("seed", seed);
        out("rain", r[8][0]);
        out("snow", r[8][1]);
        out("hail", r[8][2]);
        out("cloud", cloud);
        out("shadow", shadow);
        out("sheltered", surface[1][3] as u32);
        out("wetness", surface[3][0]);
        out("standing", surface[3][1]);
        out("snowCover", surface[3][2]);
    }
    pub fn query(&self, token: u32) -> bool {
        if token == key("attachment") {
            self.attachment()
        } else if token == key("sample") {
            self.sample(false)
        } else if token == key("sampleBatch") {
            self.sample(true)
        } else if token == key("status") {
            self.status()
        } else if token == key("budget") {
            self.budget()
        } else if token == key("field") {
            self.field(vec3("point"))
        } else if token == key("events") {
            self.events()
        } else if token == key("branch") {
            self.branch()
        } else if token == key("inspect") {
            self.inspect(REGION, false)
        } else if token == key("profile") {
            self.inspect(REGION, true)
        } else if token == key("cloud") {
            self.inspect(CLOUD, false)
        } else if token == key("surface") {
            self.inspect(SURFACE, false)
        } else if token == key("contribution") {
            self.contribution()
        } else {
            return false;
        }
        true
    }
}
