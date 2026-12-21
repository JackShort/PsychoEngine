//! Visual inspection of the exact level bake and live obstacle overlay.
//! A host supplies the drawing callback. No renderer is needed to test it.
use super::*;
use live::View;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Clear,
    Blocked,
    Edge,
    Portal,
    Link,
    Closed,
    Path,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Preview {
    pub profile: String,
    pub actor: Option<String>,
    pub from: Option<Point>,
    pub to: Option<Point>,
    pub budget: Option<usize>,
    /// Optional maximum foot elevation, useful for looking into a building.
    pub ceiling: Option<f32>,
}

impl Mesh {
    pub fn overlay(
        &self,
        terrain: &Terrain,
        physics: &Physics,
        q: &Preview,
        mut line: impl FnMut(Mark, Point, Point),
    ) -> Result<Value> {
        if q.ceiling.is_some_and(|y| !(-10000.0..=10000.).contains(&y)) {
            return Err("navigation ceiling must be in ±10000 metres".into());
        }
        if q.to.is_none() && (q.from.is_some() || q.budget.is_some()) {
            return Err("navigation overlay needs to:[x,y,z] with from or budget".into());
        }
        let v = View::new(self, terrain, physics, &q.profile, q.actor.as_deref())?;
        let layer = v.layer;
        let grid = layer.grid;
        let visible = |p: Point| q.ceiling.is_none_or(|h| p[1] <= h);
        // Highest priority first. Render backends can report truncation
        // without dropping a route behind less informative polygon edges.
        let mut path = Value::Null;
        if let Some(to) = q.to {
            let request = Request {
                actor: q.actor.clone(),
                from: q.from,
                profile: q.profile.clone(),
                to,
                budget: q.budget,
                to_level: None,
                exit: None,
            };
            let route = self.route(terrain, physics, &request, MAX_EXPANSIONS)?;
            let mut points = vec![];
            if route["reachable"] == true {
                let start = request.start(v.profile(), physics)?;
                points = serde_json::from_value::<Vec<Point>>(route["path"].clone())
                    .map_err(|e| e.to_string())?;
                if points.first().is_none_or(|&v| graph::mm(start, v) > 2) {
                    points.insert(0, start);
                }
                for edge in points.windows(2) {
                    if visible(edge[0]) && visible(edge[1]) {
                        line(Mark::Path, edge[0], edge[1]);
                    }
                }
                if let Some(&start) = points.first() {
                    line(Mark::Path, start, start);
                }
                line(Mark::Path, to, to);
            }
            path = json!({"from":route["from"],"to":to,"points":points,"status":route["status"],
                "reachable":route["reachable"],"expansions":route["expansions"],"budget":route["budget"],
                "reason":route["reason"],"controllerVerified":false});
        }
        let mut closed = 0;
        for (i, link) in self.config.links.iter().enumerate() {
            let mark = if v.link(i as u16)?.is_some() {
                closed += 1;
                Mark::Closed
            } else {
                Mark::Link
            };
            let mut segment = |a, b| {
                if visible(a) && visible(b) {
                    line(mark, a, b)
                }
            };
            if let Some(ride) = &link.ride {
                segment(link.from, ride.board);
                segment(ride.board, ride.exit);
                segment(ride.exit, link.to);
            } else {
                segment(link.from, link.to);
            }
        }
        let (mut free, mut blocked, mut outside, mut hidden) = (0, 0, 0, 0);
        let mut rows = Vec::with_capacity(grid.height);
        let mut clear_points = Vec::new();
        for row in layer.columns.chunks_exact(grid.width) {
            let mut text = String::with_capacity(grid.width);
            for column in row {
                let mut state = '-';
                for &id in column {
                    let at = v.at(id);
                    if !visible(at) {
                        hidden += 1;
                        continue;
                    }
                    if v.blocked(at, at, None)?.is_some() {
                        blocked += 1;
                        if state == '-' {
                            state = '0';
                        }
                        line(Mark::Blocked, at, at);
                    } else {
                        free += 1;
                        if free <= 10000 {
                            clear_points.push(at);
                        }
                        state = '1';
                    }
                }
                if state == '-' {
                    outside += 1;
                }
                text.push(state);
            }
            rows.push(text);
        }
        let mut polygons = 0;
        for polygon in layer.polygons() {
            let mut drawn = false;
            for i in 0..4 {
                let a = polygon.corners[i];
                let b = polygon.corners[(i + 1) % 4];
                if visible(a) && visible(b) {
                    line(Mark::Edge, a, b);
                    drawn = true;
                }
            }
            if drawn {
                polygons += 1;
            }
        }
        let mut portals = 0;
        for portal in layer.portals() {
            let [a, b] = portal.points;
            if visible(a) && visible(b) {
                line(Mark::Portal, a, b);
                portals += 1;
            }
        }
        // Tiny dots preserve the sample pattern on smooth, merged floors.
        if free <= 10000 {
            for at in clear_points {
                line(Mark::Clear, at, at);
            }
        }
        let [x, z, a, b] = grid.bounds;
        Ok(
            json!({"available":true,"source":"play.navigation","profile":q.profile,"actor":q.actor,
            "navigationRevision":v.revision,"meshRevision":self.revision,"ceiling":q.ceiling,
            "radius":layer.profile.radius,"samples":[grid.width,grid.height],"spacing":grid.spacing,
            "center":[(x+a)*0.5,(z+b)*0.5],"size":[a-x,b-z],"bounds":grid.bounds,
            "walkable":free,"blocked":blocked,"outside":outside,"hidden":hidden,"polygons":polygons,
            "portals":portals,"links":self.config.links.len(),"closed":closed,"path":path,"walkableRows":rows}),
        )
    }
}
