//! The boxes that stand for the pieces in the bounce light. A large level has
//! tens of thousands, and nearly all stay as they were. Each frame writes the
//! list over that of the last one. A piece at rest whose boxes would come to the
//! same place leaves them there, and the light looks only at what is new.
use super::*;

/// Where the boxes of a piece at rest are in the list.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Place {
    /// The frame that found them there. 0 is none.
    turn: u32,
    at: u32,
    planes_at: u32,
    planes: u32,
    split: bool,
}
#[derive(Default)]
pub struct List {
    boxes: Vec<BoxProxy>,
    planes: Vec<(usize, BoxProxy)>,
    /// How much of both this frame has.
    at: usize,
    planes_at: usize,
    turn: u32,
    /// What differs from the last frame at the same place.
    news: Vec<Range<usize>>,
    /// Whether other boxes than in the last frame have planes.
    loose: bool,
}
/// What the bounce light has to look at again.
#[derive(Default)]
pub struct News {
    /// Follows that of the last frame by one, unless a frame was left out.
    pub turn: u32,
    /// The places of the boxes that differ, in order. `None` if they don't tell.
    pub places: Option<Vec<Range<usize>>>,
}
impl std::ops::Deref for List {
    type Target = [BoxProxy];
    fn deref(&self) -> &[BoxProxy] {
        &self.boxes[..self.at]
    }
}
impl List {
    pub(super) fn begin(&mut self) {
        self.boxes.truncate(self.at);
        self.planes.truncate(self.planes_at);
        (self.at, self.planes_at, self.loose) = (0, 0, false);
        self.turn = self.turn.wrapping_add(1).max(2);
        self.news.clear();
    }
    /// The planes that tighten boxes, with the place of each box.
    pub fn planes(&self) -> &[(usize, BoxProxy)] {
        &self.planes[..self.planes_at]
    }
    pub fn news(&self) -> News {
        News { turn: self.turn, places: (!self.loose).then(|| self.news.clone()) }
    }
    pub(super) fn put(&mut self, leaves: impl Iterator<Item = rest::Leaf>) {
        let bytes = |b: &BoxProxy| bytemuck::cast::<_, [u32; 12]>(*b);
        for (one, planes) in leaves {
            let at = self.at;
            self.at += 1;
            let mut new = true;
            if let Some(old) = self.boxes.get_mut(at) {
                new = bytes(old) != bytes(&one);
                *old = one;
            } else {
                self.boxes.push(one);
            }
            // The list of planes is in the order of the boxes, so the next one
            // of the last frame is that of this box or it had none.
            let old = self.planes.get_mut(self.planes_at);
            self.loose |= old.as_ref().is_some_and(|(of, _)| *of == at) != planes.is_some();
            if let Some(planes) = planes {
                if let Some(old) = old {
                    new |= bytes(&old.1) != bytes(&planes);
                    *old = (at, planes);
                } else {
                    self.planes.push((at, planes));
                }
                self.planes_at += 1;
            }
            if new {
                match self.news.last_mut().filter(|last| last.end == at) {
                    Some(last) => last.end += 1,
                    None => self.news.push(at..at + 1),
                }
            }
        }
    }
    /// Whether these are what the last frame left here.
    fn holds(&self, leaves: &[rest::Leaf], planes: usize) -> bool {
        let bytes = |b: &BoxProxy| bytemuck::cast::<_, [u32; 12]>(*b);
        let placed = (self.at..).zip(leaves).filter_map(|(at, l)| Some((at, bytes(&l.1?))));
        leaves.iter().map(|l| bytes(&l.0)).eq(self.boxes[self.at..][..leaves.len()].iter().map(bytes))
            && placed.eq(self.planes[self.planes_at..][..planes].iter().map(|(at, p)| (*at, bytes(p))))
    }
    /// The boxes of a piece at rest, split while there are no more than `limit`.
    pub(super) fn rest(&mut self, row: &mut rest::Row, limit: usize) {
        let Some(leaves) = &row.leaves else { return };
        let split = leaves.splits(self.at, limit);
        let of = leaves.of(split);
        let mut place = Place { turn: self.turn.wrapping_sub(1), at: self.at as u32, planes_at: self.planes_at as u32, split, ..row.place };
        // The one box of a plant leans with the wind.
        let leans = !split && row.leans();
        if !leans && row.place == place {
            debug_assert!(self.holds(of, place.planes as usize));
            self.at += of.len();
            self.planes_at += place.planes as usize;
        } else {
            self.put(of.iter().map(|&(one, planes)| (if split { one } else { row.whole(one) }, planes)));
            place.planes = self.planes_at as u32 - place.planes_at;
        }
        place.turn = self.turn;
        row.place = if leans { Place::default() } else { place };
    }
}
