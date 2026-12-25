//! The boxes that stand for the pieces in the bounce light. A large level has
//! tens of thousands, and nearly all stay as they were. Each frame makes the list
//! anew on all threads, beside that of the last one. Then it tells which of them
//! differ, and the light looks only at those.
use super::*;

#[derive(Default)]
pub struct List {
    pub(super) boxes: Vec<BoxProxy>,
    /// The planes that tighten boxes, with the place of each box, in that order.
    pub(super) planes: Vec<(usize, BoxProxy)>,
    /// Those of the last frame.
    before: (Vec<BoxProxy>, Vec<(usize, BoxProxy)>),
    turn: u32,
    /// The places that differ from the last frame, once they are known. Not
    /// while other boxes have planes than did then.
    news: Option<Vec<Range<usize>>>,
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
        &self.boxes
    }
}
/// As few boxes as are worth another thread.
const SHARE: usize = 4096;
impl List {
    /// Put the last frame aside and begin with no boxes.
    pub(super) fn begin(&mut self) {
        std::mem::swap(&mut self.boxes, &mut self.before.0);
        std::mem::swap(&mut self.planes, &mut self.before.1);
        self.boxes.clear();
        self.planes.clear();
        self.turn = self.turn.wrapping_add(1).max(2);
        self.news = None;
    }
    pub fn planes(&self) -> &[(usize, BoxProxy)] {
        &self.planes
    }
    pub fn news(&self) -> News {
        News { turn: self.turn, places: self.news.clone() }
    }
    /// Find out what differs, now that all of them are there.
    pub(super) fn settle(&mut self) {
        let bytes = |b: &BoxProxy| bytemuck::cast::<_, [u32; 12]>(*b);
        let (boxes, planes) = &self.before;
        let both = self.boxes.len().min(boxes.len());
        // Of the places that both have. Those that only this frame has are new.
        let alike = planes.iter().map(|p| p.0).filter(|at| *at < both).eq(self.planes.iter().map(|p| p.0).filter(|at| *at < both));
        if !alike {
            return;
        }
        let shares: Vec<_> = (0..both).step_by(SHARE).map(|at| at..(at + SHARE).min(both)).collect();
        let mut other: Vec<usize> = world::parallel::par_map_indexed(&shares, 2, |_, share| {
            share.clone().filter(|&at| bytes(&self.boxes[at]) != bytes(&boxes[at])).collect::<Vec<_>>()
        })
        .concat();
        let turned = self.planes.iter().zip(planes).take_while(|(now, _)| now.0 < both).filter(|(now, old)| bytes(&now.1) != bytes(&old.1));
        let known = other.len();
        other.extend(turned.map(|(now, _)| now.0));
        if other.len() > known {
            other.sort_unstable();
            other.dedup();
        }
        let mut news: Vec<Range<usize>> = vec![];
        for at in other.into_iter().chain(both..self.boxes.len()) {
            match news.last_mut().filter(|last| last.end == at) {
                Some(last) => last.end += 1,
                None => news.push(at..at + 1),
            }
        }
        self.news = Some(news);
    }
}
