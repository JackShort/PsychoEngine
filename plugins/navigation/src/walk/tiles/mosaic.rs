//! The floors of a streamed region, cell by cell. What a cell holds by itself is a piece, made once
//! from its tile and shared by every region that the cell is live in. A region adds where the pieces
//! lie and the steps over their rims, which only the cells next to one that came or went have to
//! work out again. IDs and columns count through all cells, as in a mesh that is baked whole.
use super::*;
use bake::Place;

/// How many IDs share an entry in the table of cells, as a power of two.
const BLOCK: u32 = 8;

#[cfg(test)]
thread_local! {
    /// Rims that this thread has worked out, to compare the work of two builds.
    pub(crate) static RIMS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The floors of one profile in a cell, in the cell's own frame, with all that is looked up there.
#[derive(Debug)]
pub(crate) struct Piece {
    pub(super) packed: PackedLayer,
    side: u32,
    /// The foot of every span.
    at: Vec<Point>,
    /// The first span of every column, and after the last column the number of spans.
    first: Vec<u32>,
    /// How many steps the masks tell.
    steps: usize,
}
impl Piece {
    /// `None` for a packed layer whose indices lead out of it.
    pub(super) fn new(packed: PackedLayer, side: u32, margin: u32, grid_min: f32, spacing: f32) -> Option<Self> {
        if !packed.valid_cache(side) {
            return None;
        }
        let mut first = vec![0; side as usize * side as usize + 1];
        for &column in &packed.columns {
            first[column as usize + 1] += 1;
        }
        let mut before = 0;
        for n in &mut first {
            before += *n;
            *n = before;
        }
        let at = (0..packed.len()).map(|i| packed.local_at(i, side, margin, grid_min, spacing)).collect();
        let steps = packed.mask.iter().map(|m| m.count_ones() as usize).sum();
        Some(Self { packed, side, at, first, steps })
    }
    pub(super) fn len(&self) -> usize {
        self.at.len()
    }
    pub(super) fn bytes(&self) -> usize {
        self.packed.bytes() + self.at.len() * size_of::<Point>() + self.first.len() * size_of::<u32>()
    }
    #[inline]
    fn column(&self, column: usize) -> std::ops::Range<u32> {
        self.first[column]..self.first[column + 1]
    }
    #[inline]
    fn masked(&self, from: usize) -> Masked<'_> {
        Masked {
            piece: self,
            at: self.at[from],
            column: self.packed.columns[from] as i32,
            mask: self.packed.mask[from],
            turn: 0,
        }
    }
    /// Add to the listed steps of each span those of its mask, and put them in order.
    fn complete(&self, rows: Listed, me: u16) -> Listed {
        let mut out = Listed {
            steps: Vec::with_capacity(rows.steps.len() * 2),
            first: Vec::with_capacity(rows.first.len()),
            ..Default::default()
        };
        let mut all = smallvec::SmallVec::<[Step; 16]>::new();
        for span in rows.spans() {
            all.clear();
            all.extend(self.masked(span).map(|e| Step::within(e, me)));
            all.extend_from_slice(rows.get(span).unwrap_or_default());
            all.sort_by_key(Step::key);
            all.dedup_by_key(|s| s.key());
            out.first.push(out.steps.len() as u32);
            out.steps.extend_from_slice(&all);
        }
        out.first.push(out.steps.len() as u32);
        out.marks = rows.marks;
        self.counted(out)
    }
    fn counted(&self, mut listed: Listed) -> Listed {
        let hidden = listed.spans().map(|i| self.packed.mask[i].count_ones() as usize).sum::<usize>();
        listed.total = self.steps - hidden + listed.steps.len();
        listed
    }
}

/// The steps that the mask of a span tells, in order.
#[derive(Clone, Debug)]
struct Masked<'a> {
    piece: &'a Piece,
    at: Point,
    column: i32,
    mask: u8,
    turn: usize,
}
impl Masked<'_> {
    /// The first span of a column nearby.
    #[inline]
    fn beside(&self, (dx, dz): (i32, i32)) -> Cell {
        self.piece.first[(self.column + dz * self.piece.side as i32 + dx) as usize]
    }
    /// The step that a bit of the mask stands for, with the IDs of the piece.
    #[inline]
    fn step(&self, bit: usize) -> Edge {
        let (dx, dz) = DIRS[bit];
        let to = self.beside((dx, dz));
        let sides = (bit >= 4).then(|| {
            let (x, z) = (self.beside((dx, 0)), self.beside((0, dz)));
            if dz > 0 { [x, z] } else { [z, x] }
        });
        Edge { to, cost: graph::mm(self.at, self.piece.at[to as usize]).max(1), link: None, sides }
    }
    /// The next bit, in order of where it leads.
    #[inline]
    fn bit(&mut self) -> Option<usize> {
        loop {
            let &bit = BY_COLUMN.get(self.turn)?;
            self.turn += 1;
            if self.mask >> bit & 1 == 1 {
                return Some(bit);
            }
        }
    }
}
impl Iterator for Masked<'_> {
    type Item = Edge;
    #[inline]
    fn next(&mut self) -> Option<Edge> {
        self.bit().map(|bit| self.step(bit))
    }
}

/// A step that no mask tells: to a floor of several in its column, over the rim or along a link.
/// Its ends lie in one of the cells that the rim names, so it holds wherever a region counts from.
#[derive(Clone, Copy, Debug)]
struct Step {
    to: Cell,
    cost: u32,
    link: Option<u16>,
    sides: Option<[Cell; 2]>,
    /// The cells of `to` and `sides`.
    cells: [u16; 3],
}
impl Step {
    fn within(e: Edge, cell: u16) -> Self {
        Self { to: e.to, cost: e.cost, link: e.link, sides: e.sides, cells: [cell; 3] }
    }
    /// Sorts like the IDs in a region, since cells are numbered in order.
    #[allow(clippy::type_complexity)]
    fn key(&self) -> ((u16, Cell), Option<u16>, Option<[(u16, Cell); 2]>) {
        let [to, a, b] = self.cells;
        ((to, self.to), self.link, self.sides.map(|s| [(a, s[0]), (b, s[1])]))
    }
    #[inline]
    fn edge(&self, bases: &[Cell]) -> Edge {
        let base = |k: usize| bases[self.cells[k] as usize];
        Edge {
            to: base(0) + self.to,
            cost: self.cost,
            link: self.link,
            sides: self.sides.map(|[a, b]| [base(1) + a, base(2) + b]),
        }
    }
}

/// The steps of those spans of a cell whose masks don't tell them all.
#[derive(Debug, Default)]
struct Listed {
    /// Which spans these are, 64 to an entry, and how many come before the entry.
    marks: Vec<(u64, u32)>,
    /// Where the steps of each of them start, and after the last one their number.
    first: Vec<u32>,
    steps: Vec<Step>,
    /// How many steps the cell has with those of the other spans.
    total: usize,
}
impl Listed {
    /// Group steps by the span that they start from. They keep their order. The spans in `also` are
    /// listed even without a step.
    fn new(spans: usize, rows: &[(Cell, Step)], also: impl Iterator<Item = Cell>) -> Self {
        let mut marks = vec![(0u64, 0u32); spans.div_ceil(64)];
        for from in rows.iter().map(|r| r.0).chain(also) {
            marks[from as usize / 64].0 |= 1 << (from % 64);
        }
        let mut count = 0;
        for (bits, before) in &mut marks {
            *before = count;
            count += bits.count_ones();
        }
        let mut out = Self { marks, first: vec![0; count as usize + 1], steps: vec![], total: 0 };
        let ranks = rows.iter().map(|r| out.rank(r.0 as usize).expect("a marked span")).collect::<Vec<_>>();
        for &k in &ranks {
            out.first[k + 1] += 1;
        }
        for k in 1..out.first.len() {
            out.first[k] += out.first[k - 1];
        }
        if let Some(&(_, any)) = rows.first() {
            let mut next = out.first.clone();
            out.steps = vec![any; rows.len()];
            for ((_, step), k) in rows.iter().zip(ranks) {
                out.steps[next[k] as usize] = *step;
                next[k] += 1;
            }
        }
        out
    }
    #[inline]
    fn rank(&self, span: usize) -> Option<usize> {
        let (bits, before) = self.marks[span / 64];
        let bit = 1u64 << (span % 64);
        (bits & bit != 0).then(|| before as usize + (bits & (bit - 1)).count_ones() as usize)
    }
    #[inline]
    fn get(&self, span: usize) -> Option<&[Step]> {
        let k = self.rank(span)?;
        Some(&self.steps[self.first[k] as usize..self.first[k + 1] as usize])
    }
    fn spans(&self) -> impl Iterator<Item = usize> {
        self.marks.iter().enumerate().flat_map(|(k, &(mut bits, _))| {
            std::iter::from_fn(move || {
                let b = bits.trailing_zeros() as usize;
                bits &= bits.wrapping_sub(1);
                (b < 64).then_some(k * 64 + b)
            })
        })
    }
}

/// What the neighbours of a cell decide about it. It holds in every region with the same ones.
#[derive(Debug)]
struct Rim {
    /// This cell and the live ones around it, above and below, in order.
    near: Vec<([i32; 3], Arc<Piece>)>,
    /// The height of the origin. Heights are compared in the frame of the region, which rounds them.
    level: i32,
    listed: Arc<Listed>,
    /// The neighbours that a step of this cell leads to, and those that one leads to but none back.
    joined: Vec<[i32; 3]>,
    once: Vec<[i32; 3]>,
}

/// A cell of a region.
#[derive(Clone, Debug)]
struct Placed {
    cell: [i32; 3],
    /// Its spans, by the IDs of the region.
    base: Cell,
    end: Cell,
    /// Its place in the region, in cells, and the column of the region that its first one is.
    square: [usize; 2],
    corner: usize,
    off: [f32; 3],
    piece: Arc<Piece>,
    rim: Arc<Rim>,
    /// The steps of the rim, or with links in the cell those and the links.
    listed: Arc<Listed>,
    /// The first ID of each cell that `listed` names.
    bases: Vec<Cell>,
}
impl Placed {
    #[inline]
    fn at(&self, i: usize) -> Point {
        shift_point(self.piece.at[i], self.off)
    }
}

/// The steps out of one span, in order.
#[derive(Clone, Debug)]
pub(in crate::walk) struct Steps<'a>(Source<'a>);
#[derive(Clone, Debug)]
enum Source<'a> {
    Whole(std::slice::Iter<'a, Edge>),
    Listed(std::slice::Iter<'a, Step>, &'a [Cell]),
    Masked(Masked<'a>, Cell),
}
impl<'a> Steps<'a> {
    #[inline]
    pub fn whole(edges: &'a [Edge]) -> Self {
        Self(Source::Whole(edges.iter()))
    }
    /// The next step that leads to a span as wanted. The others cost no more than a look at it.
    #[inline]
    pub fn next_to(&mut self, mut wanted: impl FnMut(Cell) -> bool) -> Option<Edge> {
        match &mut self.0 {
            Source::Whole(edges) => edges.find(|e| wanted(e.to)).copied(),
            Source::Listed(steps, bases) => {
                steps.find(|s| wanted(bases[s.cells[0] as usize] + s.to)).map(|s| s.edge(bases))
            }
            Source::Masked(steps, base) => loop {
                let bit = steps.bit()?;
                if wanted(*base + steps.beside(DIRS[bit])) {
                    let e = steps.step(bit);
                    return Some(Edge { to: *base + e.to, sides: e.sides.map(|s| s.map(|n| *base + n)), ..e });
                }
            },
        }
    }
    /// Only where the plain passages along the grid lead. This is quicker to tell than whole steps.
    pub fn plain(mut self) -> impl Iterator<Item = Cell> + 'a {
        if let Source::Masked(steps, _) = &mut self.0 {
            // The other bits are diagonals.
            steps.mask &= 0b1111;
        }
        std::iter::from_fn(move || match &mut self.0 {
            Source::Whole(edges) => edges.find(|e| e.link.is_none() && e.sides.is_none()).map(|e| e.to),
            Source::Listed(steps, bases) => {
                steps.find(|s| s.link.is_none() && s.sides.is_none()).map(|s| bases[s.cells[0] as usize] + s.to)
            }
            Source::Masked(steps, base) => steps.bit().map(|bit| *base + steps.beside(DIRS[bit])),
        })
    }
}
impl Iterator for Steps<'_> {
    type Item = Edge;
    #[inline]
    fn next(&mut self) -> Option<Edge> {
        self.next_to(|_| true)
    }
}

#[derive(Clone, Debug)]
pub(in crate::walk) struct Mosaic {
    /// Columns per edge of a cell.
    side: usize,
    /// Columns of the region in a row.
    width: usize,
    /// In order of the cells.
    placed: Vec<Placed>,
    /// In which cell every block of IDs starts.
    table: Vec<u32>,
    /// Which cells stand on each square of the region: where its part of `over` starts.
    squares: Vec<u32>,
    over: Vec<u32>,
}
impl Mosaic {
    /// Put pieces together that lie in order of their cells. What `prev` knows of a cell whose
    /// neighbours are the same is taken from there.
    pub(super) fn new(
        prev: Option<&Self>,
        pieces: Vec<([i32; 3], Arc<Piece>)>,
        grid: &Grid,
        side: u32,
        origin: [i32; 3],
        size: u32,
        [x0, z0]: [i32; 2],
    ) -> Self {
        let side = side as usize;
        let across = grid.width / side;
        let mut squares = vec![0; across * (grid.height / side) + 1];
        let mut end = 0;
        let blank = Arc::new(Rim { near: vec![], level: 0, listed: Default::default(), joined: vec![], once: vec![] });
        let mut placed = Vec::with_capacity(pieces.len());
        for (cell, piece) in pieces {
            let [x, z] = [(0, x0), (2, z0)].map(|(k, o)| (i64::from(cell[k]) - i64::from(o)) as usize);
            squares[z * across + x + 1] += 1;
            let base = end;
            end += piece.len() as Cell;
            placed.push(Placed {
                cell,
                base,
                end,
                square: [x, z],
                corner: (z * grid.width + x) * side,
                off: cell_offset(cell, origin, size),
                piece,
                rim: blank.clone(),
                listed: blank.listed.clone(),
                bases: vec![],
            });
        }
        for k in 1..squares.len() {
            squares[k] += squares[k - 1];
        }
        let mut next = squares.clone();
        let mut over = vec![0; placed.len()];
        for (k, p) in placed.iter().enumerate() {
            let next = &mut next[p.square[1] * across + p.square[0]];
            over[*next as usize] = k as u32;
            *next += 1;
        }
        let mut table = Vec::with_capacity((end as usize >> BLOCK) + 1);
        for (k, p) in placed.iter().enumerate() {
            while (table.len() << BLOCK) < p.end as usize {
                table.push(k as u32);
            }
        }
        let mut out = Self { side, width: grid.width, placed, table, squares, over };
        let near = (0..out.placed.len()).map(|k| out.near(k)).collect::<Vec<_>>();
        let known = |k: usize| {
            let (near, cell) = (&near[k], out.placed[k].cell);
            prev.and_then(|p| {
                let old = &p.placed[p.placed.binary_search_by_key(&cell, |v| v.cell).ok()?].rim;
                let same = |(n, (c, piece)): (&u32, &([i32; 3], Arc<Piece>))| {
                    let now = &out.placed[*n as usize];
                    now.cell == *c && Arc::ptr_eq(&now.piece, piece)
                };
                (old.level == origin[1] && old.near.len() == near.len() && near.iter().zip(&old.near).all(same))
                    .then(|| old.clone())
            })
        };
        let known = (0..out.placed.len()).map(known).collect::<Vec<_>>();
        #[cfg(test)]
        RIMS.set(RIMS.get() + known.iter().filter(|rim| rim.is_none()).count());
        // Rims don't depend on each other.
        let rims = world::parallel::par_map_indexed(&known, 2, |k, known| {
            known.clone().unwrap_or_else(|| Arc::new(out.rim(k, &near[k], origin[1])))
        });
        for (k, (rim, near)) in rims.into_iter().zip(&near).enumerate() {
            let bases = near.iter().map(|&n| out.placed[n as usize].base).collect();
            let p = &mut out.placed[k];
            p.listed = rim.listed.clone();
            p.rim = rim;
            p.bases = bases;
        }
        out
    }
    pub fn len(&self) -> usize {
        self.placed.last().map_or(0, |p| p.end as usize)
    }
    /// The live cells on the square of a cell and on the eight around it, in order.
    fn near(&self, k: usize) -> Vec<u32> {
        let across = self.width / self.side;
        let down = (self.squares.len() - 1) / across;
        let [x, z] = self.placed[k].square;
        let mut out = Vec::with_capacity(9);
        for z in z.saturating_sub(1)..(z + 2).min(down) {
            for x in x.saturating_sub(1)..(x + 2).min(across) {
                out.extend_from_slice(self.stack(z * across + x));
            }
        }
        out.sort_unstable();
        out
    }
    #[inline]
    fn stack(&self, square: usize) -> &[u32] {
        &self.over[self.squares[square] as usize..self.squares[square + 1] as usize]
    }
    /// Work out the steps of a cell that lead over its rim, those that its neighbours have into it
    /// without one back, and with them all that its masks leave out.
    fn rim(&self, k: usize, near: &[u32], level: i32) -> Rim {
        let side = self.side as i32;
        let here = &self.placed[k];
        let near = near.iter().map(|&n| &self.placed[n as usize]).collect::<Vec<_>>();
        let me = near.iter().position(|n| n.cell == here.cell).expect("a cell is near itself");
        let mut around: [[smallvec::SmallVec<[usize; 2]>; 3]; 3] = Default::default();
        let by = |n: &Placed| [n.cell[0] - here.cell[0], n.cell[2] - here.cell[2]];
        for (slot, n) in near.iter().enumerate() {
            let [x, z] = by(n);
            around[(z + 1) as usize][(x + 1) as usize].push(slot);
        }
        // The floor at a height over a column that is counted from the corner of this cell. Of two
        // that are as close, the one with the lower ID.
        let find = |[x, z]: [i32; 2], y: f32| {
            // Quicker than a division, and it is never further than one cell.
            let split = |v: i32| if v < 0 { (0, v + side) } else if v < side { (1, v) } else { (2, v - side) };
            let ((dx, x), (dz, z)) = (split(x), split(z));
            let column = (z * side + x) as usize;
            let mut best = None::<(f32, usize, Cell)>;
            for &slot in &around[dz][dx] {
                let n = near[slot];
                for i in n.piece.column(column) {
                    let dy = (n.piece.at[i as usize][1] + n.off[1] - y).abs();
                    if dy <= SEAM && best.is_none_or(|b| dy < b.0) {
                        best = Some((dy, slot, i));
                    }
                }
            }
            best.map(|(_, slot, i)| (slot, i))
        };
        // The end of a step of a neighbour, or of this cell itself.
        let end = |slot: usize, v: PackedTarget| match v {
            PackedTarget::Local(i) => Some((slot, i)),
            PackedTarget::Remote([x, z], y) => {
                let n = near[slot];
                let [dx, dz] = by(n);
                find([x + dx * side, z + dz * side], y + n.off[1])
            }
        };
        let ortho = |s: &OrthoSeam| (s.from, PackedTarget::Remote(s.col, s.y), None, s.cost);
        let diag = |s: &DiagSeam| (s.from, s.to, Some(s.sides), s.cost);
        let step = |slot, (to, sides, cost): (PackedTarget, Option<[PackedTarget; 2]>, u32)| {
            let to = end(slot, to)?;
            let sides = match sides {
                Some([a, b]) => Some([end(slot, a)?, end(slot, b)?]),
                None => None,
            };
            Some((to, sides, cost))
        };
        let row = |((cell, to), sides, cost): ((usize, Cell), Option<[(usize, Cell); 2]>, u32)| {
            let [a, b] = sides.map_or([0; 2], |s| s.map(|v| v.0 as u16));
            Step { to, cost, link: None, sides: sides.map(|s| s.map(|v| v.1)), cells: [cell as u16, a, b] }
        };

        let packed = &here.piece.packed;
        let mut rows = Vec::with_capacity(packed.extra.len() + 2 * packed.seams());
        rows.extend(packed.extra.iter().map(|e| {
            (e.from, Step::within(Edge { to: e.to, cost: e.cost, link: None, sides: e.sides }, me as u16))
        }));
        let (mut joined, mut once) = (vec![false; near.len()], vec![false; near.len()]);
        let own = packed.seams_ortho.iter().map(|s| (ortho(s), true));
        let own = own.chain(packed.seams_once.iter().map(|s| (ortho(s), false)));
        for ((from, to, sides, cost), both) in own.chain(packed.seams_diag.iter().map(|s| (diag(s), true))) {
            if let Some(found) = step(me, (to, sides, cost)) {
                let led = if both { &mut joined } else { &mut once };
                led[found.0.0] = true;
                rows.push((from, row(found)));
            }
        }
        // A step baked on one side only still joins both ways, unless its bake found the way back
        // closed.
        let mine = Listed::new(here.piece.len(), &rows, [].into_iter());
        for (slot, n) in near.iter().enumerate() {
            let [dx, dz] = by(n);
            let inside =
                |[x, z]: [i32; 2]| (0..side).contains(&(x + dx * side)) && (0..side).contains(&(z + dz * side));
            let packed = &n.piece.packed;
            let seams = packed.seams_ortho.iter().map(ortho);
            for (from, to, sides, cost) in seams.chain(packed.seams_diag.iter().map(diag)) {
                if !match to {
                    PackedTarget::Local(_) => slot == me,
                    PackedTarget::Remote(column, _) => inside(column),
                } {
                    continue;
                }
                let Some(found) = step(slot, (to, sides, cost)).filter(|f| f.0.0 == me) else {
                    continue;
                };
                let ((_, to), sides, _) = found;
                let back =
                    |s: Step| (s.cells[0] as usize, s.to) == (slot, from) && s.sides.is_some() == sides.is_some();
                if !mine.get(to as usize).unwrap_or_default().iter().any(|s| back(*s))
                    && !(slot == me && here.piece.masked(to as usize).any(|e| back(Step::within(e, me as u16))))
                {
                    rows.push((to, row(((slot, from), sides, cost))));
                }
            }
        }
        let cells = |set: Vec<bool>| {
            set.iter().zip(&near).filter(|(on, n)| **on && n.cell != here.cell).map(|(_, n)| n.cell).collect()
        };
        Rim {
            listed: Arc::new(here.piece.complete(Listed::new(here.piece.len(), &rows, [].into_iter()), me as u16)),
            joined: cells(joined),
            once: cells(once),
            near: near.iter().map(|n| (n.cell, n.piece.clone())).collect(),
            level,
        }
    }
    /// Give some spans other steps than their cells do. The links of a region do this, and the next
    /// region starts without them.
    pub(super) fn relist(&mut self, changed: &BTreeMap<Cell, Edges>) {
        for p in &mut self.placed {
            if changed.range(p.base..p.end).next().is_none() {
                continue;
            }
            // A link may lead to any cell, so every end is named by its ID in the region.
            let mut rows = vec![];
            for i in p.listed.spans().filter(|&i| !changed.contains_key(&(p.base + i as Cell))) {
                let steps = p.listed.get(i).unwrap_or_default();
                rows.extend(steps.iter().map(|s| (i as Cell, Step::within(s.edge(&p.bases), 0))));
            }
            for (id, edges) in changed.range(p.base..p.end) {
                rows.extend(edges.iter().map(|e| (id - p.base, Step::within(*e, 0))));
            }
            let also = changed.range(p.base..p.end).map(|(id, _)| id - p.base);
            p.listed = Arc::new(p.piece.counted(Listed::new(p.piece.len(), &rows, also)));
            p.bases = vec![0];
        }
    }
    /// How many steps all spans have together.
    pub(super) fn steps(&self) -> usize {
        self.placed.iter().map(|p| p.listed.total).sum()
    }
    /// The first span of each cell and the one after its last.
    pub(super) fn ranges(&self) -> Vec<([i32; 3], u32, u32)> {
        self.placed.iter().map(|p| (p.cell, p.base, p.end)).collect()
    }
    /// Note which cells the steps of their spans join, and which only one way.
    pub(super) fn joins(&self, joined: &mut BTreeSet<([i32; 3], [i32; 3])>, once: &mut BTreeSet<([i32; 3], [i32; 3])>) {
        for p in &self.placed {
            joined.extend(p.rim.joined.iter().map(|&n| (p.cell.min(n), p.cell.max(n))));
            once.extend(p.rim.once.iter().map(|&n| (p.cell, n)));
        }
    }
    #[inline]
    fn find(&self, id: Cell) -> (&Placed, usize) {
        let mut k = self.table[(id >> BLOCK) as usize] as usize;
        while self.placed[k].end <= id {
            k += 1;
        }
        let p = &self.placed[k];
        (p, (id - p.base) as usize)
    }
    pub(super) fn cell(&self, id: Cell) -> [i32; 3] {
        self.find(id).0.cell
    }
    #[inline]
    pub fn at(&self, id: Cell) -> Point {
        let (p, i) = self.find(id);
        p.at(i)
    }
    fn column_at(&self, p: &Placed, i: usize) -> usize {
        let column = p.piece.packed.columns[i] as usize;
        p.corner + column / self.side * self.width + column % self.side
    }
    pub fn column_of(&self, id: Cell) -> usize {
        let (p, i) = self.find(id);
        self.column_at(p, i)
    }
    pub fn span(&self, id: Cell) -> Place<'_> {
        let (p, i) = self.find(id);
        let packed = &p.piece.packed;
        Place {
            column: self.column_at(p, i),
            at: p.at(i),
            normal: packed.normals[i],
            support: &packed.supports[packed.support_idx[i] as usize],
        }
    }
    #[inline]
    pub fn edges(&self, id: Cell) -> Steps<'_> {
        let (p, i) = self.find(id);
        Steps(match p.listed.get(i) {
            Some(steps) => Source::Listed(steps.iter(), &p.bases),
            None => Source::Masked(p.piece.masked(i), p.base),
        })
    }
    /// The spans of a column, highest first.
    pub fn column(&self, column: usize) -> bake::Stack {
        let (x, z) = (column % self.width, column / self.width);
        let square = z / self.side * (self.width / self.side) + x / self.side;
        let local = z % self.side * self.side + x % self.side;
        let mut out = bake::Stack::new();
        for &k in self.stack(square) {
            let p = &self.placed[k as usize];
            out.extend(p.piece.column(local).map(|i| p.base + i));
        }
        if out.len() > 1 {
            out.sort_by(|&a, &b| self.at(b)[1].total_cmp(&self.at(a)[1]).then(a.cmp(&b)));
        }
        out
    }
}
