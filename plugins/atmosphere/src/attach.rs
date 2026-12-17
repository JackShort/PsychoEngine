//! Optional attachment of a region, cloud or receiver to a live actor. Access
//! is read-only. World offsets are metres and deliberately ignore actor scale.
use super::*;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Link {
    id: u32,
    target: u32,
    offset: Vec3,
    orient: u32,
    available: u32,
}
impl State {
    fn link(&self, g: usize, id: u32) -> Option<usize> {
        if id == 0 {
            return None;
        }
        self.links[g].iter().position(|a| a.id == id)
    }
    pub fn detach(&mut self, g: usize, id: u32) {
        if let Some(i) = self.link(g, id) {
            self.links[g][i] = Link::default();
        }
    }
    pub fn controlled(&self, g: usize, id: u32) -> u32 {
        if let Some(i) = self.link(g, id) {
            let rotate = self.links[g][i].orient != 0;
            match g {
                REGION => 8192 | if rotate { 65536 } else { 0 },
                CLOUD => 1 | 1024,
                _ => 1 | if rotate { 4 } else { 0 },
            }
        } else {
            0
        }
    }
    pub fn attach(&mut self) -> Result<(), (u32, u32, u32)> {
        let g = uint("kind") as usize - 1;
        let id = uint("id");
        let target = uint("target");
        if self.find(g, id).is_none() {
            return Err((3, key("id"), id));
        }
        if target == 0 {
            self.detach(g, id);
            return Ok(());
        }
        if psy::pose(target).is_none() {
            return Err((3, key("target"), 0));
        }
        let slot = self
            .link(g, id)
            .or_else(|| self.links[g].iter().position(|a| a.id == 0))
            .ok_or((4, key("id"), CAP as u32))?;
        self.links[g][slot] = Link {
            id,
            target,
            offset: vec3("offset"),
            orient: uint("orient"),
            available: 1,
        };
        self.cancel(g, id, self.controlled(g, id));
        Ok(())
    }
    pub fn attachment(&self) {
        let g = uint("kind") as usize - 1;
        let id = uint("id");
        let link = self
            .link(g, id)
            .map_or(Link::default(), |i| self.links[g][i]);
        out("tick", self.tick);
        out("id", id);
        out("kind", g as u32 + 1);
        out("found", self.find(g, id).is_some() as u32);
        out("attached", (link.id != 0) as u32);
        out("available", link.available);
        out("target", if link.available == 0 { 0 } else { link.target });
        out("offset", link.offset);
        out("orient", link.orient)
    }
    pub fn anchors(&mut self) {
        for g in 0..3 {
            for i in 0..CAP {
                let link = self.links[g][i];
                if link.id == 0 {
                    continue;
                }
                let Some(slot) = self.find(g, link.id) else {
                    continue;
                };
                self.calls += 1;
                let Some(pose) = psy::pose(link.target) else {
                    // Freeze the last valid pose. A script can detach or rebind.
                    self.links[g][i].available = 0;
                    continue;
                };
                let b = at(g, slot);
                let pos = b + if g == SURFACE { 0 } else { 1 };
                let q = pose.rotation;
                let offset = if link.orient != 0 {
                    field::local(link.offset, [-q[0], -q[1], -q[2], q[3]])
                } else {
                    link.offset
                };
                let xyz = add(pose.translation, offset);
                if xyz.iter().any(|v| !v.is_finite() || v.abs() > 100000.) {
                    self.links[g][i].available = 0;
                    continue;
                }
                self.links[g][i].available = 1;
                let next = row(xyz, self.p[pos][3]);
                if self.p[pos] != next {
                    self.p[pos] = next;
                    self.dirty = 1;
                }
                if g != CLOUD && link.orient != 0 {
                    let rot = b + if g == REGION { 3 } else { 2 };
                    if self.p[rot] != q {
                        self.p[rot] = q;
                        self.dirty = 1;
                    }
                }
            }
        }
    }
}
