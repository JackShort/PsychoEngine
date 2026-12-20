//! Follower bookkeeping for streamed regions: a released actor drops its
//! follower, and a moved frame origin moves every stored foot position.
use super::*;

fn add(p: &mut Point, d: [f32; 3]) {
    for i in 0..3 {
        p[i] += d[i]
    }
}
impl Agents {
    pub(crate) fn forget(&mut self, id: &str) {
        self.followers.remove(id);
        self.long.remove(id);
    }
    pub(crate) fn shift(&mut self, d: [f32; 3]) {
        for a in self.followers.values_mut() {
            add(&mut a.goal.to, d);
            add(&mut a.last, d);
            if let Some(p) = &mut a.track.next {
                add(p, d)
            }
            if let Some(t) = &mut a.route {
                add(&mut t.to, d)
            }
        }
    }
}
