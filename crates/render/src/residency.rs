//! Bounded residency for clustered model pages. The foundation and every
//! conventional page keep the bump region at the front of the model buffers.
//! Hierarchy pages share a pool behind it, sized from the profile budget.
//! A page leaves the pool only when the GPU has not needed it for `HOLD`
//! observed frames, least recently needed first. Eviction clears the page's
//! address before the next submission, so a cut can never select it, and a
//! cut that wants it again requests it like any other missing page.
use serde_json::{json,Value};
use std::collections::{BTreeMap,BTreeSet};

/// Observed cut frames a page stays protected after it was last needed or
/// installed. Covers the three-deep readback ring and split views, which
/// report demand in turn.
pub const HOLD:u64=8;

/// First-fit free list over one buffer, in elements. Free runs coalesce.
#[derive(Debug,Clone)]
pub struct Pool{
    free:BTreeMap<u32,u32>,
    capacity:u32,
}
impl Pool{
    pub fn new(capacity:u32)->Self{
        let mut free=BTreeMap::new();
        if capacity>0{free.insert(0,capacity);}
        Self{free,capacity}
    }
    pub fn capacity(&self)->u32{self.capacity}
    pub fn used_total(&self)->u32{self.capacity-self.free.values().sum::<u32>()}
    #[cfg(test)]
    pub fn used(&self)->u32{self.used_total()}
    pub fn largest(&self)->u32{self.free.values().copied().max().unwrap_or(0)}
    /// One past the last allocated element, zero when empty.
    pub fn end(&self)->u32{
        match self.free.last_key_value(){
            Some((&start,&len)) if start+len==self.capacity=>start,
            _=>self.capacity,
        }
    }
    pub fn alloc(&mut self,n:u32)->Option<u32>{
        if n==0{return Some(0)}
        let (&start,&len)=self.free.iter().find(|entry|*entry.1>=n)?;
        self.free.remove(&start);
        if len>n{self.free.insert(start+n,len-n);}
        Some(start)
    }
    pub fn release(&mut self,start:u32,n:u32){
        if n==0{return}
        debug_assert!(start+n<=self.capacity);
        let mut first=start;
        let mut len=n;
        if let Some((&before,&size))=self.free.range(..start).next_back(){
            debug_assert!(before+size<=start,"double free");
            if before+size==start{first=before;len+=size;self.free.remove(&before);}
        }
        if let Some(&size)=self.free.get(&(start+n)){
            self.free.remove(&(start+n));
            len+=size;
        }
        debug_assert!(self.free.range(first..first+len).next().is_none(),"overlapping free");
        self.free.insert(first,len);
    }
    /// A pool of `capacity` elements that holds exactly these runs, given in
    /// ascending order.
    fn holding(capacity:u32,runs:impl Iterator<Item=[u32;2]>)->Self{
        let mut free=BTreeMap::new();
        let mut next=0;
        for [start,n] in runs.filter(|r|r[1]>0){
            debug_assert!(start>=next&&start+n<=capacity,"overlapping or outside runs");
            if start>next{free.insert(next,start-next);}
            next=start+n;
        }
        if next<capacity{free.insert(next,capacity-next);}
        Self{free,capacity}
    }
}

/// Most pages and bytes that one frame may slide while the pool shrinks.
pub const SLIDE_PAGES:usize=8;
pub const SLIDE_BYTES:usize=8<<20;

/// What the pool needs next to follow a changed budget.
#[derive(Debug,PartialEq,Eq)]
pub enum Fit{
    /// Nothing to do.
    Settled,
    /// Pages the view still needs hold more than the budget. The cut must
    /// ask for less before the pool can shrink.
    Crowded,
    /// Slide these pages toward the front, in this order.
    Slide(Vec<Move>),
    /// Every page lies inside this many vertices and indices. Allocate
    /// buffers of that size, copy, and call `swapped`.
    Swap([u32;2]),
}

#[derive(Debug,Clone,Copy)]
pub struct Entry{
    /// [first, count] in the vertex and index pools.
    pub vertex:[u32;2],
    pub index:[u32;2],
    pub bytes:usize,
    /// Cut frame during which the page was installed.
    pub installed:u64,
}

/// GPU demand as the readback ring last reported it: the newest observed cut
/// frame and, per page ID, the last observed frame whose cut needed it.
#[derive(Default,Clone)]
pub struct Demand{
    pub seen:u64,
    pub needed:Vec<u64>,
}
impl Demand{
    fn last(&self,page:u32)->u64{self.needed.get(page as usize).copied().unwrap_or(0)}
}

/// One page sliding toward the front of the pools: [from, to] in each.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Move{
    pub page:u32,
    pub vertex:[u32;2],
    pub index:[u32;2],
    pub vertices:u32,
    pub indices:u32,
}

#[derive(Debug)]
pub struct Admission{
    pub vertex:u32,
    pub index:u32,
    pub evicted:Vec<u32>,
    /// Resident pages to relocate, in order, after the evictions and before
    /// the new page's writes. Empty unless free space was fragmented.
    pub moves:Vec<Move>,
}

pub struct Residency{
    vertices:Pool,
    indices:Pool,
    stride:usize,
    /// Profile budget in bytes of resident hierarchy pages.
    pub budget:usize,
    /// Current ceiling, at most the budget unless the pool itself is
    /// smaller. Diagnostics may lower it.
    pub limit:usize,
    entries:BTreeMap<u32,Entry>,
    used:usize,
    peak:usize,
    evictions:u64,
    returns:u64,
    deferred:u64,
    evicted:BTreeSet<u32>,
    last_evicted:Vec<u32>,
    compactions:u64,
    moved_bytes:u64,
    /// Vertices and indices of all hierarchy pages, and of the largest.
    total:[u64;2],
    largest:[u64;2],
    /// Bytes of each hierarchy page, for the ones that are not resident.
    pub sizes:BTreeMap<u32,usize>,
    /// The budget changed and the pool has not followed yet.
    resizing:bool,
    resizes:u64,
}

impl Residency{
    /// `pages` lists every hierarchy page as (vertices, indices). With a
    /// budget above their sum the pool holds all of them and nothing is ever
    /// evicted. Otherwise each pool scales to the budget plus one largest
    /// page, the headroom fragmentation needs.
    pub fn new(budget:usize,stride:usize,pages:&[(u32,u32)])->Self{
        let total=[pages.iter().map(|p|u64::from(p.0)).sum(),pages.iter().map(|p|u64::from(p.1)).sum()];
        let largest=[pages.iter().map(|p|u64::from(p.0)).max().unwrap_or(0),pages.iter().map(|p|u64::from(p.1)).max().unwrap_or(0)];
        let mut out=Self{vertices:Pool::new(0),indices:Pool::new(0),stride,budget,limit:budget,
            entries:BTreeMap::new(),used:0,peak:0,evictions:0,returns:0,deferred:0,evicted:BTreeSet::new(),last_evicted:vec![],
            compactions:0,moved_bytes:0,total,largest,sizes:BTreeMap::new(),resizing:false,resizes:0};
        let [v,i]=out.capacity(budget);
        (out.vertices,out.indices)=(Pool::new(v),Pool::new(i));
        out
    }
    /// The largest budget whose pool stays within `most` vertices and indices.
    /// `total` and `largest` count the vertices and indices of all pages and of
    /// the largest one. Both halves of the pool shrink together: room for
    /// vertices is lost when there is none for the indices of their pages.
    pub fn room(stride:usize,total:[u64;2],largest:[u64;2],most:[u64;2])->usize{
        let all=total[0] as u128*stride as u128+total[1] as u128*4;
        (0..2).filter(|&k|total[k]>most[k])
            .map(|k|(most[k].saturating_sub(largest[k]) as u128*all/total[k] as u128) as usize)
            .min().unwrap_or(usize::MAX)
    }
    /// Vertices and indices of a pool for this budget.
    fn capacity(&self,budget:usize)->[u32;2]{
        let all=self.total[0] as usize*self.stride+self.total[1] as usize*4;
        std::array::from_fn(|k|{
            let n=self.total[k];
            if all<=budget{return n as u32}
            let scaled=(n as u128*budget as u128).div_ceil(all as u128) as u64;
            (scaled+self.largest[k]).min(n) as u32
        })
    }
    /// Follow a new budget. The ceiling changes at once, and `fit` then
    /// leads the pool to its new size. A lower ceiling that a diagnostic
    /// set stays.
    #[cfg(any(test,not(target_arch="wasm32")))]
    pub fn retarget(&mut self,budget:usize){
        self.limit=if self.limit==self.budget{budget}else{self.limit.min(budget)};
        self.budget=budget;
        self.resizing=self.capacity(budget)!=[self.vertices.capacity(),self.indices.capacity()];
    }
    /// The next step toward the pool's new size. `most` is what the buffers
    /// may hold on this device. The pages come from the graphics card's own
    /// copy, so a resize never loads anything again.
    #[cfg(any(test,not(target_arch="wasm32")))]
    pub fn fit(&mut self,most:[u32;2])->Fit{
        if !self.resizing{return Fit::Settled}
        if self.used>self.budget{return Fit::Crowded}
        let size=self.capacity(self.budget.min(Self::room(self.stride,self.total,self.largest,most.map(u64::from))));
        // Pages can hold more of one kind than the average page does.
        let want=[size[0].min(most[0]).max(self.vertices.used_total()),size[1].min(most[1]).max(self.indices.used_total())];
        if want==[self.vertices.capacity(),self.indices.capacity()]{self.resizing=false;return Fit::Settled}
        if self.vertices.end()>want[0]{return Fit::Slide(self.slide(0))}
        if self.indices.end()>want[1]{return Fit::Slide(self.slide(1))}
        Fit::Swap(want)
    }
    /// Close the lowest gaps between pages in the vertex pool (0) or index
    /// pool (1), as far as one frame may go. Moving the two apart keeps every
    /// step valid: a page lands where the pages before it have already left.
    #[cfg(any(test,not(target_arch="wasm32")))]
    fn slide(&mut self,kind:usize)->Vec<Move>{
        let mut order=self.entries.iter().map(|(&p,e)|(if kind==0{e.vertex}else{e.index},p)).collect::<Vec<_>>();
        order.sort_unstable();
        let (mut next,mut bytes,mut moves)=(0,0,vec![]);
        for ([start,n],page) in order{
            if start!=next&&n>0{
                let e=self.entries.get_mut(&page).unwrap();
                if !moves.is_empty()&&(moves.len()==SLIDE_PAGES||bytes+e.bytes>SLIDE_BYTES){break}
                let mut m=Move{page,vertex:[e.vertex[0];2],index:[e.index[0];2],vertices:e.vertex[1],indices:e.index[1]};
                if kind==0{m.vertex[1]=next;e.vertex[0]=next;}else{m.index[1]=next;e.index[0]=next;}
                bytes+=e.bytes;
                moves.push(m);
            }
            next+=n;
        }
        self.moved_bytes+=bytes as u64;
        let mut runs=self.entries.values().map(|e|if kind==0{e.vertex}else{e.index}).collect::<Vec<_>>();
        runs.sort_unstable();
        let pool=if kind==0{&mut self.vertices}else{&mut self.indices};
        *pool=Pool::holding(pool.capacity(),runs.into_iter());
        moves
    }
    /// The pool is on its way to a smaller size.
    #[cfg(not(target_arch="wasm32"))]
    pub fn shrinking(&self)->bool{
        let [v,i]=self.capacity(self.budget);
        self.resizing&&(v<self.vertices.capacity()||i<self.indices.capacity())
    }
    /// The buffers now have the size that `fit` asked for.
    #[cfg(any(test,not(target_arch="wasm32")))]
    pub fn swapped(&mut self,[v,i]:[u32;2]){
        for (pool,n,kind) in [(&mut self.vertices,v,0),(&mut self.indices,i,1)]{
            let mut runs=self.entries.values().map(|e|if kind==0{e.vertex}else{e.index}).collect::<Vec<_>>();
            runs.sort_unstable();
            *pool=Pool::holding(n,runs.into_iter());
        }
        self.resizing=false;
        self.resizes+=1;
        self.hold_budget();
    }
    /// The card had no room for the new buffers. Keep the old ones until the
    /// budget changes again.
    #[cfg(any(test,not(target_arch="wasm32")))]
    pub fn stay(&mut self){
        self.resizing=false;
        self.hold_budget();
    }
    /// A pool below its budget's size counts as that much smaller a budget.
    /// Otherwise pages would load for room that is not there.
    #[cfg(any(test,not(target_arch="wasm32")))]
    fn hold_budget(&mut self){
        let [v,i]=self.capacity(self.budget);
        if v>self.vertices.capacity()||i>self.indices.capacity(){
            let bytes=self.pool_bytes().min(self.budget);
            self.budget=bytes;
            self.limit=self.limit.min(bytes);
        }
    }
    /// One past the last used vertex and index.
    #[cfg(any(test,not(target_arch="wasm32")))]
    pub fn ends(&self)->[u32;2]{[self.vertices.end(),self.indices.end()]}
    /// What the views need as a share of the budget: the pages they use now
    /// and the `missing` ones they ask for next. Zero under a diagnostic's
    /// ceiling, which tests how a too small pool behaves.
    pub fn crowd(&self,demand:&Demand,missing:impl Iterator<Item=u32>)->f32{
        if self.limit!=self.budget{return 0.}
        let held=self.entries.iter().filter(|(p,_)|demand.last(**p)+HOLD>demand.seen).map(|(_,e)|e.bytes).sum::<usize>();
        let asked=missing.filter(|p|!self.entries.contains_key(p)).filter_map(|p|self.sizes.get(&p)).sum::<usize>();
        (held+asked) as f32/self.budget.max(1) as f32
    }
    /// One past the last pooled index any resident page owns.
    pub fn index_end(&self)->u32{self.indices.end()}
    pub fn pool(&self)->(u32,u32){(self.vertices.capacity(),self.indices.capacity())}
    pub fn pool_bytes(&self)->usize{self.vertices.capacity() as usize*self.stride+self.indices.capacity() as usize*4}
    #[cfg(any(test, feature = "verification"))]
    pub fn used(&self)->usize{self.used}
    #[cfg(any(test, feature = "verification"))]
    pub fn entry(&self,page:u32)->Option<&Entry>{self.entries.get(&page)}
    #[cfg(any(test, feature = "verification"))]
    pub fn resident(&self)->impl Iterator<Item=(&u32,&Entry)>{self.entries.iter()}
    /// Set the ceiling. `None` restores the profile budget.
    pub fn set_limit(&mut self,bytes:Option<usize>)->usize{
        self.limit=bytes.unwrap_or(self.budget);
        self.limit
    }
    fn bytes(&self,v:u32,i:u32)->usize{v as usize*self.stride+i as usize*4}
    fn evictable(&self,page:u32,entry:&Entry,demand:&Demand)->bool{
        demand.seen>=entry.installed+HOLD&&demand.last(page)+HOLD<=demand.seen
    }
    /// Evictable pages, least recently needed first. Ties go to the older
    /// installation, then the lower ID, so the order is reproducible.
    pub fn candidates(&self,demand:&Demand)->Vec<u32>{
        let mut out=self.entries.iter().filter(|(p,e)|self.evictable(**p,e,demand))
            .map(|(&p,e)|(demand.last(p),e.installed,p)).collect::<Vec<_>>();
        out.sort_unstable();
        out.into_iter().map(|v|v.2).collect()
    }
    fn remove(&mut self,page:u32){
        if let Some(e)=self.entries.remove(&page){
            self.vertices.release(e.vertex[0],e.vertex[1]);
            self.indices.release(e.index[0],e.index[1]);
            self.used-=e.bytes;
            self.evictions+=1;
            self.evicted.insert(page);
        }
    }
    /// Whether a page of this size could be installed now, counting the
    /// space eviction may free. Fragmentation can still defer it.
    pub fn admissible(&self,v:u32,i:u32,demand:&Demand)->bool{
        let bytes=self.bytes(v,i);
        if bytes>self.limit||v>self.vertices.capacity()||i>self.indices.capacity(){return false}
        let spare=self.candidates(demand).iter().map(|p|self.entries[p].bytes).sum::<usize>();
        self.used+bytes<=self.limit.saturating_add(spare)
    }
    fn place(&mut self,v:u32,i:u32)->Option<(u32,u32)>{
        let a=self.vertices.alloc(v)?;
        let Some(b)=self.indices.alloc(i)else{self.vertices.release(a,v);return None};
        Some((a,b))
    }
    /// Find room for a page, evicting least recently needed pages that the
    /// GPU has not used for `HOLD` frames. Returns `None`, with nothing
    /// evicted, when the page cannot fit without removing a needed page.
    pub fn admit(&mut self,page:u32,v:u32,i:u32,frame:u64,demand:&Demand)->Option<Admission>{
        if self.entries.contains_key(&page){return None}
        let bytes=self.bytes(v,i);
        // Plan the evictions on a copy first. A refusal must leave every
        // resident page in place.
        let order=self.candidates(demand);
        let mut trial=(self.vertices.clone(),self.indices.clone(),self.used);
        let mut take=0;
        let mut compact=false;
        loop{
            if trial.2+bytes<=self.limit{
                let mut probe=(trial.0.clone(),trial.1.clone());
                if probe.0.alloc(v).is_some()&&probe.1.alloc(i).is_some(){break}
                // Enough space, only scattered: sliding the resident pages
                // together opens one run at the end of each pool.
                if trial.0.capacity()-trial.0.used_total()>=v&&trial.1.capacity()-trial.1.used_total()>=i{compact=true;break}
            }
            let Some(&victim)=order.get(take)else{self.deferred+=1;return None};
            let e=self.entries[&victim];
            trial.0.release(e.vertex[0],e.vertex[1]);
            trial.1.release(e.index[0],e.index[1]);
            trial.2-=e.bytes;
            take+=1;
        }
        let evicted=order[..take].to_vec();
        for &p in &evicted{self.remove(p)}
        let moves=if compact{self.compact()}else{vec![]};
        let (a,b)=self.place(v,i).expect("planned allocation");
        if self.evicted.contains(&page){self.returns+=1;}
        self.entries.insert(page,Entry{vertex:[a,v],index:[b,i],bytes,installed:frame});
        self.used+=bytes;
        self.peak=self.peak.max(self.used);
        self.last_evicted.clone_from(&evicted);
        Some(Admission{vertex:a,index:b,evicted,moves})
    }
    /// Slide every resident page to the lowest free addresses, keeping
    /// their order in each pool. No destination passes its source. Apply
    /// the vertex moves in ascending vertex destination and then the index
    /// moves in ascending index destination: no move then writes a range a
    /// later move still has to read.
    pub fn compact(&mut self)->Vec<Move>{
        let mut by_vertex=self.entries.iter().map(|(&p,e)|(e.vertex[0],p)).collect::<Vec<_>>();
        let mut by_index=self.entries.iter().map(|(&p,e)|(e.index[0],p)).collect::<Vec<_>>();
        by_vertex.sort_unstable();
        by_index.sort_unstable();
        let mut target=BTreeMap::<u32,[u32;2]>::new();
        let mut next=0;
        for (_,p) in by_vertex{
            target.entry(p).or_default()[0]=next;
            next+=self.entries[&p].vertex[1];
        }
        let used_v=next;
        next=0;
        for (_,p) in by_index{
            target.entry(p).or_default()[1]=next;
            next+=self.entries[&p].index[1];
        }
        let used_i=next;
        let mut moves=vec![];
        for (&p,&[v,i]) in &target{
            let e=self.entries.get_mut(&p).unwrap();
            if e.vertex[0]!=v||e.index[0]!=i{
                moves.push(Move{page:p,vertex:[e.vertex[0],v],index:[e.index[0],i],vertices:e.vertex[1],indices:e.index[1]});
                self.moved_bytes+=e.bytes as u64;
            }
            e.vertex[0]=v;
            e.index[0]=i;
        }
        self.vertices=Pool::new(self.vertices.capacity());
        self.vertices.alloc(used_v);
        self.indices=Pool::new(self.indices.capacity());
        self.indices.alloc(used_i);
        self.compactions+=1;
        moves
    }
    /// Evict until the resident bytes fit the ceiling or nothing more may
    /// go. Used when a diagnostic lowers the ceiling.
    pub fn trim(&mut self,demand:&Demand)->Vec<u32>{
        let mut out=vec![];
        if self.used<=self.limit{return out}
        for page in self.candidates(demand){
            if self.used<=self.limit{break}
            self.remove(page);
            out.push(page);
        }
        out
    }
    pub fn report(&self,demand:&Demand)->Value{
        let candidates=self.candidates(demand);
        json!({"budget":self.budget,"limit":self.limit,"poolBytes":self.pool_bytes(),
            "poolVertices":self.vertices.capacity(),"poolIndices":self.indices.capacity(),
            "residentBytes":self.used,"peakResidentBytes":self.peak,"residentPages":self.entries.len(),
            "evictablePages":candidates.len(),"protectedPages":self.entries.len()-candidates.len(),
            "evictions":self.evictions,"returns":self.returns,"deferred":self.deferred,
            "evictedPages":self.evicted.iter().filter(|p|!self.entries.contains_key(p)).collect::<Vec<_>>(),
            "lastEvicted":self.last_evicted,
            "largestFreeVertices":self.vertices.largest(),"largestFreeIndices":self.indices.largest(),
            "compactions":self.compactions,"movedBytes":self.moved_bytes,"resizing":self.resizing,"resizes":self.resizes,
            "hold":HOLD,"observedFrame":demand.seen})
    }
}

#[cfg(test)]
mod tests{
    use super::*;

    fn demand(seen:u64,needed:&[(u32,u64)])->Demand{
        let mut d=Demand{seen,needed:vec![0;64]};
        for &(p,f) in needed{d.needed[p as usize]=f;}
        d
    }

    #[test]
    fn free_runs_coalesce_and_first_fit_reuses_the_lowest_hole(){
        let mut pool=Pool::new(100);
        let a=pool.alloc(30).unwrap();
        let b=pool.alloc(30).unwrap();
        let c=pool.alloc(30).unwrap();
        assert_eq!((a,b,c,pool.used(),pool.largest(),pool.end()),(0,30,60,90,10,90));
        assert!(pool.alloc(11).is_none());
        pool.release(b,30);
        assert_eq!(pool.alloc(20),Some(30));
        pool.release(30,20);
        pool.release(a,30);
        assert_eq!(pool.end(),90);
        pool.release(c,30);
        assert_eq!((pool.used(),pool.largest(),pool.end()),(0,100,0));
        let mut full=Pool::new(10);
        full.alloc(10);
        assert_eq!(full.end(),10);
        assert_eq!(pool.alloc(0),Some(0));
        assert_eq!(pool.alloc(100),Some(0));
    }

    #[test]
    fn a_budget_above_the_scene_keeps_every_page_and_never_evicts(){
        let pages=[(100,300),(50,90)];
        let mut r=Residency::new(1<<20,40,&pages);
        assert_eq!(r.pool(),(150,390));
        let d=demand(100,&[]);
        assert!(r.admit(40,100,300,1,&d).is_some());
        assert!(r.admit(41,50,90,1,&d).unwrap().evicted.is_empty());
        assert_eq!(r.used(),150*40+390*4);
        assert!(r.trim(&d).is_empty());
    }

    #[test]
    fn eviction_takes_the_least_recently_needed_page_and_spares_needed_ones(){
        // Four equal pages, room for two.
        let pages=[(10,30);4];
        let size=10*40+30*4;
        let mut r=Residency::new(2*size,40,&pages);
        let mut d=demand(0,&[]);
        r.admit(32,10,30,1,&d).unwrap();
        r.admit(33,10,30,2,&d).unwrap();
        // Both are too new to evict, so a third page waits.
        d=demand(5,&[]);
        assert!(r.admit(34,10,30,5,&d).is_none());
        assert_eq!(r.used(),2*size);
        // 32 was needed recently. 33 last at frame 3.
        d=demand(20,&[(32,19),(33,3)]);
        let a=r.admit(34,10,30,20,&d).unwrap();
        assert_eq!(a.evicted,[33]);
        assert!(r.entry(33).is_none()&&r.entry(32).is_some());
        // A page needed within HOLD frames is never a candidate.
        d=demand(30,&[(32,23),(34,29)]);
        assert!(r.candidates(&d).is_empty());
        assert!(r.admit(35,10,30,30,&d).is_none());
        assert!(!r.admissible(10,30,&d));
        // Returning to 33 re-installs it once 32 goes quiet.
        d=demand(40,&[(32,31),(34,39)]);
        assert!(r.admissible(10,30,&d));
        assert_eq!(r.admit(33,10,30,40,&d).unwrap().evicted,[32]);
        let report=r.report(&d);
        assert_eq!((report["evictions"].as_u64(),report["returns"].as_u64(),report["deferred"].as_u64()),(Some(2),Some(1),Some(2)));
        assert_eq!(report["evictedPages"],json!([32]));
    }

    #[test]
    fn a_refused_page_evicts_nothing_and_trim_respects_a_lower_ceiling(){
        let pages=[(10,30),(10,30),(40,120)];
        let small=10*40+30*4;
        let mut r=Residency::new(2*small,40,&pages);
        let d=demand(50,&[]);
        r.admit(32,10,30,1,&d).unwrap();
        r.admit(33,10,30,1,&d).unwrap();
        // Larger than the ceiling. No resident page may go for it.
        assert!(r.admit(34,40,120,50,&d).is_none());
        assert!(!r.admissible(40,120,&d));
        assert_eq!(r.resident().count(),2);
        r.set_limit(Some(small));
        assert_eq!(r.trim(&d),[32]);
        assert_eq!(r.used(),small);
        assert_eq!(r.set_limit(None),2*small);
    }

    #[test]
    fn scattered_space_compacts_in_order_and_opens_one_run(){
        // Five pages of 10 vertices and 30 indices, the pools exactly full.
        let pages=[(10,30);5];
        let mut r=Residency::new(1<<20,40,&pages);
        let quiet=demand(100,&[]);
        for p in 32..37{r.admit(p,10,30,1,&quiet).unwrap();}
        // Free the second and fourth pages. A 20-vertex page fits the
        // budget, but no run of 20 is free.
        r.set_limit(Some(3*(10*40+30*4)));
        let busy=demand(100,&[(32,99),(34,99),(36,99)]);
        assert_eq!(r.trim(&busy),[33,35]);
        r.set_limit(None);
        let a=r.admit(40,20,60,100,&busy).unwrap();
        assert!(a.evicted.is_empty());
        assert_eq!(a.moves,[
            Move{page:34,vertex:[20,10],index:[60,30],vertices:10,indices:30},
            Move{page:36,vertex:[40,20],index:[120,60],vertices:10,indices:30},
        ]);
        assert_eq!((a.vertex,a.index),(30,90));
        for m in &a.moves{assert!(m.vertex[1]<=m.vertex[0]&&m.index[1]<=m.index[0]);}
        let mut spans=r.resident().map(|(_,e)|e.vertex).collect::<Vec<_>>();
        spans.sort_unstable();
        assert_eq!(spans,[[0,10],[10,10],[20,10],[30,20]]);
        assert_eq!(r.report(&busy)["compactions"].as_u64(),Some(1));
        // Index moves in index order never overwrite a later source even
        // when the vertex order differs.
        let mut order=a.moves.clone();
        order.sort_unstable_by_key(|m|m.index[1]);
        for (k,m) in order.iter().enumerate(){
            for later in &order[k+1..]{
                assert!(m.index[1]+m.indices<=later.index[0]);
            }
        }
    }

    #[test]
    fn a_new_budget_leads_the_pool_to_its_size(){
        let pages=[(10,30);8];
        let size=10*40+30*4;
        let quiet=demand(100,&[]);
        let mut r=Residency::new(8*size,40,&pages);
        for p in 32..40{r.admit(p,10,30,1,&quiet).unwrap();}
        assert_eq!(r.fit([u32::MAX;2]),Fit::Settled);
        // A budget that still holds the whole scene changes nothing.
        r.retarget(20*size);
        assert_eq!(r.fit([u32::MAX;2]),Fit::Settled);
        assert_eq!(r.pool(),(80,240));
        // Four pages must stay. The pool may not pass over the others.
        let busy=demand(100,&[(33,99),(35,99),(37,99),(39,99)]);
        r.retarget(4*size);
        assert_eq!(r.fit([u32::MAX;2]),Fit::Crowded);
        assert_eq!(r.trim(&busy),[32,34,36,38]);
        // The new pool holds the budget and one spare page.
        let slid=|m:&Fit|match m{Fit::Slide(m)=>m.iter().map(|m|(m.page,m.vertex,m.index)).collect::<Vec<_>>(),_=>vec![]};
        assert_eq!(slid(&r.fit([u32::MAX;2])),[(33,[10,0],[30,30]),(35,[30,10],[90,90]),(37,[50,20],[150,150]),(39,[70,30],[210,210])]);
        assert_eq!(slid(&r.fit([u32::MAX;2])),[(33,[0,0],[30,0]),(35,[10,10],[90,30]),(37,[20,20],[150,60]),(39,[30,30],[210,90])]);
        assert_eq!(r.fit([u32::MAX;2]),Fit::Swap([50,150]));
        r.swapped([50,150]);
        assert_eq!((r.pool(),r.fit([u32::MAX;2])),((50,150),Fit::Settled));
        assert_eq!(r.admit(32,10,30,100,&busy).map(|a|a.evicted.len()),None);
        // Growing needs no move. A device limit holds the size down.
        r.retarget(8*size);
        assert_eq!(r.fit([70,u32::MAX]),Fit::Swap([70,210]));
        r.swapped([70,210]);
        assert_eq!(r.admit(32,10,30,100,&busy).unwrap().vertex,40);
        assert_eq!((r.budget,r.limit),(70*40+210*4,70*40+210*4));
        // Nor does it grow when the card has no room.
        r.retarget(8*size);
        assert_eq!(r.fit([u32::MAX;2]),Fit::Swap([80,240]));
        r.stay();
        assert_eq!((r.pool(),r.budget,r.fit([u32::MAX;2])),((70,210),70*40+210*4,Fit::Settled));
        // A ceiling set by a diagnostic survives a budget above it.
        r.set_limit(Some(2*size));
        r.retarget(6*size);
        assert_eq!((r.limit,r.budget),(2*size,6*size));
        assert_eq!(r.crowd(&busy,std::iter::empty()),0.);
    }

    #[test]
    fn a_pool_that_grows_toward_a_low_index_limit_takes_no_vertices_it_cannot_use(){
        let pages=[(10,30);8];
        let size=10*40+30*4;
        let quiet=demand(100,&[]);
        for most in 60..=240{
            let mut r=Residency::new(size,40,&pages);
            assert_eq!(r.pool(),(20,60));
            r.admit(32,10,30,1,&quiet).unwrap();
            r.retarget(8*size);
            if let Fit::Swap(new)=r.fit([1000,most]){
                assert!(new[1]<=most&&new[1]+3>most,"{most}: {new:?}");
                assert!(new[0]*3<=new[1]+3,"{most}: {new:?}");
                r.swapped(new);
                assert_eq!(r.fit([1000,most]),Fit::Settled);
            }
            // Every page that the indices have room for gets its vertices.
            for p in 33..32+most/30{assert!(r.admit(p,10,30,1,&quiet).is_some(),"{most}: page {p}");}
        }
    }

    #[test]
    fn crowding_counts_pages_in_use_and_pages_asked_for(){
        let mut r=Residency::new(400,40,&[(1,40);4]);
        r.sizes=(32..36).map(|p|(p,200)).collect();
        let quiet=demand(100,&[]);
        r.admit(32,1,40,1,&quiet).unwrap();
        r.admit(33,1,40,1,&quiet).unwrap();
        let busy=demand(100,&[(32,99),(33,50)]);
        assert_eq!(r.crowd(&busy,std::iter::empty()),0.5);
        assert_eq!(r.crowd(&busy,[34,35,32].into_iter()),1.5);
    }

    #[test]
    fn fragmented_pools_evict_until_a_contiguous_run_opens(){
        // Pool of 30 vertices: three pages of 10. Free the middle one,
        // then ask for 20, which needs an adjacent eviction as well.
        let pages=[(10,3),(10,3),(10,3)];
        let mut r=Residency::new(1<<20,40,&pages);
        let d=demand(100,&[(33,95)]);
        for p in 32..35{r.admit(p,10,3,1,&d).unwrap();}
        r.set_limit(Some(2*(10*40+3*4)));
        assert_eq!(r.trim(&d),[32]);
        r.set_limit(None);
        // 33 is protected. Evicting 32 and 34 leaves two separate holes of
        // 10, so 33 slides to the front and the new page takes the rest.
        let mut full=Residency::new(1<<20,40,&pages);
        for p in 32..35{full.admit(p,10,3,1,&d).unwrap();}
        assert_eq!(full.candidates(&d),[32,34]);
        let a=full.admit(40,20,3,100,&d).unwrap();
        assert_eq!(a.evicted,[32,34]);
        assert_eq!(a.moves,[Move{page:33,vertex:[10,0],index:[3,0],vertices:10,indices:3}]);
        assert_eq!((a.vertex,a.index),(10,3));
        // With 33 and the new page both protected nothing can make room.
        let d=demand(120,&[(33,119),(40,119)]);
        assert!(full.admit(41,10,3,120,&d).is_none());
        assert_eq!(full.resident().count(),2);
    }
}
