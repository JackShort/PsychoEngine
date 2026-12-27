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
/// The source for stretches of unmoved boxes and planes.
pub(super) struct Previous<'a> {
    boxes: &'a [BoxProxy],
    planes: &'a [(usize, BoxProxy)],
}
/// A prepared row keeps its boxes exactly until it changes or sways. Keep
/// its identity too, so freeing a row and making another at the same address
/// can never use the wrong boxes. No new references while the city rests.
struct Entry {
    piece: std::sync::Arc<rest::Prepared>,
    start: [usize; 2],
    end: [usize; 2],
}
#[derive(Default)]
pub(super) struct Runs {
    entries: Vec<Entry>,
    used: usize,
    limit: usize,
    through: [usize; 2],
    kept: Vec<([usize; 2], [usize; 2])>,
}
impl Runs {
    /// A different budget could change which pieces stand as one box.
    pub fn begin(&mut self, limit: usize) {
        if self.limit != limit {
            self.entries.clear();
            self.limit = limit;
        }
        self.used = 0;
        self.kept.clear();
    }
    #[cfg(test)]
    pub fn retained(&self) -> usize { self.kept.len() }
    pub fn end(&mut self) {
        self.entries.truncate(self.used);
    }
    pub fn retains(&mut self, piece: &std::sync::Arc<rest::Prepared>, at: [usize; 2]) -> bool {
        let start = if self.through == [0; 2] { at } else { self.through };
        let Some(entry) = self.entries.get(self.used) else { return false };
        if entry.start != start || !std::sync::Arc::ptr_eq(piece, &entry.piece) {
            return false;
        }
        self.used += 1;
        self.through = entry.end;
        true
    }
    pub fn put(&mut self, piece: &std::sync::Arc<rest::Prepared>, start: [usize; 2], end: [usize; 2]) {
        let entry = Entry { piece: piece.clone(), start, end };
        if let Some(last) = self.entries.get_mut(self.used) {
            *last = entry;
        } else {
            self.entries.push(entry);
        }
        self.used += 1;
    }
    pub fn flush(&mut self, from: &Previous, boxes: &mut Vec<BoxProxy>, planes: &mut Vec<(usize, BoxProxy)>) {
        if self.through != [0; 2] {
            self.kept.push(([boxes.len(), planes.len()], self.through));
            boxes.extend_from_slice(&from.boxes[boxes.len()..self.through[0]]);
            planes.extend_from_slice(&from.planes[planes.len()..self.through[1]]);
            self.through = [0; 2];
        }
    }
}
/// As few boxes as are worth another thread.
const SHARE: usize = 4096;
impl List {
    pub(super) fn previous(&self) -> Previous<'_> {
        Previous { boxes: &self.before.0, planes: &self.before.1 }
    }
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
    pub(super) fn settle(&mut self, runs: &Runs) {
        let bytes = |b: &BoxProxy| bytemuck::cast::<_, [u32; 12]>(*b);
        let (boxes, planes) = &self.before;
        let both = self.boxes.len().min(boxes.len());
        // Of the places that both have. Those that only this frame has are new.
        let mut other = vec![];
        let mut turned = vec![];
        let mut prior = [0; 2];
        // The skipped boxes and planes were copied from these exact places.
        let tail = [both, self.planes.len().max(planes.len())];
        for (end, next) in runs.kept.iter().copied().chain([(tail, tail)]) {
            let [first, plane] = prior;
            prior = next;
            let last = end[0];
            let now = &self.planes[plane..end[1].min(self.planes.len())];
            let old = &planes[plane..end[1].min(planes.len())];
            if !now.iter().map(|p| p.0).take_while(|at| *at < both)
                .eq(old.iter().map(|p| p.0).take_while(|at| *at < both)) {
                return;
            }
            let changed = |at: usize| bytes(&self.boxes[at]) != bytes(&boxes[at]);
            if last - first <= SHARE {
                other.extend((first..last).filter(|&i| changed(i)));
            } else {
                let shares: Vec<_> = (first..last).step_by(SHARE).map(|at| at..(at + SHARE).min(last)).collect();
                other.extend(world::parallel::par_map_indexed(&shares, 2, |_, share| {
                    share.clone().filter(|&i| changed(i)).collect::<Vec<_>>()
                }).into_iter().flatten());
            }
            turned.extend(now.iter().zip(old).take_while(|(n, _)| n.0 < both)
                .filter(|(n, o)| bytes(&n.1) != bytes(&o.1)).map(|(n, _)| n.0));
        }
        if !turned.is_empty() {
            other.extend(turned);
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
