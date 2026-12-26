//! A read-only, exact observation of the last submitted indirect draw.
//! The three buffers are copied together before mapping. Diagnostics replay
//! source spans in the same order in which the GPU packed the index list.
use super::*;
use crate::refinement::{ACTIVE, APEX, Cuts, Element, FIELDS, FOLIAGE_DENSE, KEPT, Record, SHED, SW_RASTER, walk::state, words};
use std::{collections::BTreeMap,ops::Range};

type Batch=(Range<u32>,Range<u32>);
const REASON:[&str;9]=["invalid","parent","fallback","leaf","refined","frustum","occluded","descendant","inactive"];

/// What became of a node. The cut does not visit those of placements out of
/// view, so what is left there of an earlier one counts for nothing. Nor does it
/// visit most that lie below a closed one.
fn reason(choice:&[u32],draw:&Element)->u32{
    match (choice[0]&ACTIVE,draw.instance){(0,None)=>8,(0,_)=>7,_=>choice[2]}
}
/// Where a node's indices lie among those of its placement: those of its block,
/// then its own.
fn destination(decisions:&[u32],places:usize,node:usize)->u32{
    decisions[state(places,node)*4+3]+decisions[node*4+3]
}

struct Snapshot {
    feedback: Vec<u32>,
    commands: Vec<u32>,
    decisions: Vec<u32>,
    grants: Vec<u32>,
}
/// The CPU side of one submitted cut: its nodes, commands and the page
/// table and allocation lengths it was prepared with.
struct Plan<'a>{
    records:&'a [Record],
    elements:&'a [Element],
    committed:&'a [[u32;2]],
    committed_extent:&'a [u32],
    output:usize,
    /// Nodes that the table has room for.
    places:usize,
    /// Indices of levels that stand unpacked in front of the output.
    front:u32,
}
impl<'a> Plan<'a>{
    fn of(c:&'a Cuts,records:&'a [Record])->Self{
        Plan{records,elements:&c.elements,committed:&c.committed,committed_extent:&c.committed_extent,output:c.cap,places:c.places(),front:c.front() as u32}
    }
}
impl Snapshot {
    fn selected(&self,cuts:&Cuts,records:&[Record])->Result<Vec<Batch>, String>{
        self.check(Plan::of(cuts,records))
    }
    fn check(&self,cuts:Plan<'_>)->Result<Vec<Batch>, String>{
        let mut result=Vec::with_capacity((self.feedback[0] as usize).min(cuts.records.len()));
        let mut sw_result=Vec::new();
        let mut spans=vec![0u32;cuts.elements.len()];
        let mut sw_spans=vec![0u32;cuts.elements.len()];
        let (mut sw_clusters,mut sw_indices,mut hw_clusters)=(0u32,0u32,0u32);
        // [wanted, least, first, mode, sw_size] per element, as allocate left them.
        let grants=self.grants.chunks_exact(crate::refinement::GRANT/4).map(|g|[g[0],g[1],g[2],g[3],g[7]]).collect::<Vec<_>>();
        if grants.len()<cuts.elements.len(){return Err("Missing output grants".into())}
        let whole=|j:usize|grants[j][3]&(APEX|SHED)==0;
        let mut counts=[0u32;8];
        // Evicted pages hand their range to later pages. Two live pages may
        // never share an index, or a cut could draw a stranger's triangles.
        let mut live=cuts.committed.iter().zip(cuts.committed_extent).enumerate().skip(1)
            .filter(|(_,(a,_))|a[1]!=0).map(|(page,(a,&n))|(a[0],n,page)).collect::<Vec<_>>();
        live.sort_unstable();
        if let Some(w)=live.windows(2).find(|w|w[0].0+w[0].1>w[1].0){
            return Err(format!("Pages {} and {} share index storage",w[0].2,w[1].2))
        }
        for (i,(node,choice)) in cuts.records.iter().zip(self.decisions.chunks_exact(4)).enumerate(){
            // Nobody holds this place.
            if node.mesh[2]==0{continue}
            let [parent,index,extra,packed]=node.tree;
            let draw=&cuts.elements[index as usize];
            let reason=reason(choice,draw);
            if (reason==8)!=draw.instance.is_none(){return Err(format!("Cluster at row {i} does not follow its placement"))}
            if reason==8{continue}
            if reason==0||reason>8{return Err(format!("Invalid cluster reason {reason} at row {i}"))}
            counts[reason as usize]+=u32::from(choice[0]&ACTIVE!=0);
            // Every active root has an explicit decision. Every refined
            // parent opens *all* its children. Other parents open none.
            let reachable=parent==u32::MAX||self.decisions[parent as usize*4+2]==4;
            if reachable==(reason==7){return Err(format!("Uncovered or duplicate branch at row {i}"))}
            let [page,first,n,detail]=node.mesh;
            let resolved=detail!=0&&cuts.committed[detail as usize][1]!=0;
            if (reason==4&&!resolved)||(reason==2&&(detail==0||resolved))||((1..=3).contains(&reason)&&((reason==3)!=(detail==0))){
                return Err(format!("Invalid refinement state at row {i}"))
            }
            if reason>3{continue}
            let address=cuts.committed[page as usize];
            // While a level stands in, the roots may still be on their way.
            let absent=address[1]==0;
            if absent&&(parent!=u32::MAX||whole(index as usize)){return Err(format!("Selected missing page {page}"))}
            if !absent&&first.checked_add(n).is_none_or(|end|end>cuts.committed_extent[page as usize]){
                return Err(format!("Span at row {i} leaves page {page}'s allocation"))
            }
            let j=index as usize;
            let first=address[0]+first;
            let instance=draw.instance.unwrap();
            let base=grants[j][2];
            let sw=choice[0]&SW_RASTER!=0&&(reason==1||reason==3);
            if sw{
                sw_spans[j]+=n;
                if whole(j){
                    sw_clusters+=1;
                    sw_indices+=n;
                    sw_result.push((first..first+n,instance..instance+1));
                }
            }else{
                spans[j]+=n;
                if whole(j){
                    hw_clusters+=1;
                    result.push((base+destination(&self.decisions,cuts.places,i),j,(first..first+n,instance..instance+1)));
                }
                let count=packed>>8;
                if reason==2&&count!=0 {
                    spans[j]+=count;
                    if whole(j){result.push((base+destination(&self.decisions,cuts.places,i)+n,j,(extra..extra+count,instance..instance+1)));}
                }
            }
        }
        // Each element wants its cut, or its apex once far enough, and
        // costs at least its floor. Allocate packs the grants in element
        // order, serves buckets nearest first, and sheds only past the edge.
        let v=&self.feedback;
        let edge=v[19];
        let (mut next,mut drawn,mut apexes,mut shed)=(0u32,0u32,0u32,0u32);
        // Levels that stand unpacked in front of the output take none of it.
        let (mut kept,mut kept_indices)=(vec![],0u32);
        for (j,(draw,args)) in cuts.elements.iter().zip(self.commands.chunks_exact(5)).enumerate(){
            let [wanted,least,first,mode,sw_grant]=grants[j];
            let total_span=spans[j]+sw_spans[j];
            let apex=mode&APEX!=0&&total_span>0;
            // An apex draw names its level. A shed draw takes the floor,
            // whatever it wanted.
            let level=(mode&APEX!=0).then(||draw.apex.get((mode>>13&7) as usize).copied()).flatten();
            let shedding=mode&SHED!=0;
            let full=match level{
                None=>draw.floor,
                Some([page,first,n])=>{
                    let address=cuts.committed[page as usize];
                    if address[1]==0||page!=0&&n>cuts.committed_extent[page as usize]{
                        return Err(format!("Level of command {j} drawn without its page {page}"))
                    }
                    [if page==0{first}else{address[0]+first},n]
                }
            };
            let source=if shedding{draw.floor}else{full};
            let floor=draw.floor[1];
            let expect=if apex{[full[1],full[1].min(floor),0]}else if total_span==0{[0,0,0]}else{[total_span,total_span.min(floor),sw_spans[j]]};
            let bucket=mode>>8&31;
            let count=if shedding{least}else{wanted.saturating_sub(sw_grant)};
            let stands=mode&KEPT!=0;
            let start=if stands{args[2]}else{cuts.front+first};
            // A shed draw still names what it wanted before hidden parts went.
            let honest=if shedding&&!apex{total_span>0&&least==floor&&wanted>=total_span&&wanted<=draw.capacity}else{[wanted,least,sw_grant]==expect};
            if total_span>draw.capacity||!honest||mode&APEX!=0&&(level.is_none()||total_span==0)||
                shedding&&(least>=wanted||bucket<edge)||edge<32&&bucket>edge&&least<wanted&&!shedding||
                first!=next||args!=[count,1,start,0,0]||stands&&(shedding||mode&APEX==0||start+count>cuts.front){
                return Err(format!("Invalid indirect arguments at command {j}"))
            }
            if !whole(j)&&count>0{
                let instance=draw.instance.ok_or("Floor drawn for an inactive cluster")?;
                let batch=(source[0]..source[0]+count,instance..instance+1);
                if stands{kept.push(batch);kept_indices+=count;}else{result.push((first,j,batch));}
                apexes+=u32::from(apex&&!shedding);
                shed+=u32::from(shedding);
                hw_clusters+=1;
            }
            if !stands{next+=count;}
            drawn+=u32::from(count>0);
        }
        result.sort_unstable_by_key(|(offset,_,_)|*offset);
        let mut ends=grants.iter().map(|g|g[2]).collect::<Vec<_>>();
        for (offset,j,(indices,_)) in &result{
            if ends[*j]!=*offset{return Err(format!("Gap or overlap in indirect draw {j}"))}
            ends[*j]+=indices.len() as u32;
        }
        // The demand is that of the first run, which drew hidden parts as well.
        let demand=grants.iter().map(|g|g[0]).sum::<u32>();
        if (next+sw_indices) as usize>cuts.output||shed>0&&v[18] as usize<=cuts.output||v[18]<demand{
            return Err("Cluster output grants exceed or misuse the shared output".into())
        }
        if v[7]!=0||v[10]!=next+kept_indices||v[0]!=counts[1]+counts[2]+counts[3]||v[13]!=drawn||[v[16],v[17]]!=[apexes,shed]||
            [v[2],v[12],v[1],v[3],v[4],v[5]]!=counts[2..]||[v[20],v[21],v[22]]!=[sw_clusters,sw_indices,hw_clusters]{
            return Err("Indirect command counts disagree with cluster decisions".into())
        }
        let mut all:Vec<Batch>=result.into_iter().map(|(_,_,span)|span).chain(kept).collect();
        all.extend(sw_result);
        Ok(all)
    }
}

impl Renderer {
    async fn read_cluster_cut(&self,c:&Cuts)->JsResult<Snapshot>{
        if c.frame==0{return Err(err("draw a frame before reading cluster decisions"))}
        let parts=[&c.feedback,c.latest().1,&c.status,&c.grants];
        let buffer=self.staging(parts.iter().map(|b|b.size() as usize).sum());
        let mut encoder=self.device.create_command_encoder(&Default::default());
        let mut offset=0;
        for b in parts {
            encoder.copy_buffer_to_buffer(b,0,&buffer,offset,b.size());
            offset+=b.size();
        }
        self.queue.submit([encoder.finish()]);
        let bytes=mapped(&buffer).await?;
        let (feedback,rest)=bytes.split_at(c.feedback.size()as usize);
        let (commands,rest)=rest.split_at(c.commands.size()as usize);
        let (decisions,grants)=rest.split_at(c.status.size()as usize);
        Ok(Snapshot{feedback:words(feedback),commands:words(commands),decisions:words(decisions),grants:words(&grants[..c.grants.size() as usize])})
    }
    pub(super) async fn cluster_list(&self,c:&Cuts)->JsResult<Vec<Batch>>{
        let catalog=&self.steady.world.manifest;
        let records=c.records(if c.prototype{&catalog.prototype_hierarchy}else{&catalog.visuals.hierarchy});
        self.read_cluster_cut(c).await?.selected(c,&records).map_err(err)
    }
    pub(super) async fn cluster_summary(&self,from:usize,limit:usize)->JsResult<Value>{
        let geo=&self.steady.world;
        let manifest=&geo.manifest;
        let mut rows=vec![];
        let mut domains=vec![];
        let mut pages=BTreeMap::new();
        let mut count=0;
        let mut errors=vec![];
        let mut selected=0usize;
        let mut capacity=0;
        for (cut,_) in geo.cuts(){
            let data=self.read_cluster_cut(cut).await?;
            let name=if cut.prototype{"prototype"}else{"visual"};
            let records=cut.records(if cut.prototype{&manifest.prototype_hierarchy}else{&manifest.visuals.hierarchy});
            match data.selected(cut,&records){
                Ok(_)=>selected+=data.feedback[0] as usize,
                Err(error)=>errors.push(format!("{name}: {error}")),
            }
            let mut decisions=cut.stats(&data.feedback);
            decisions["domain"]=json!(name);
            decisions["supportIndices"]=json!(records.iter().zip(data.decisions.chunks_exact(4))
                .filter(|(node,v)|node.mesh[2]!=0&&reason(v,&cut.elements[node.tree[1] as usize])==2).map(|(node,_)|node.tree[3]>>8).sum::<u32>());
            decisions["gpu"]=cut.report();
            domains.push(decisions);
            capacity+=cut.bytes;
            let mut counts=BTreeMap::<u32,[u32;3]>::new();
            for (i,(node,v)) in records.iter().zip(data.decisions.chunks_exact(4)).enumerate(){
                if node.mesh[2]==0{continue}
                let [page,first,indices,detail]=node.mesh;
                let [parent,command,extra,packed]=node.tree;
                let level=packed&255;
                let support=packed>>8;
                let item=&cut.elements[command as usize];
                let why=reason(v,item);
                let active=matches!(why,1..=3);
                // A placement drawing its apex or shed to its floor draws
                // only that range, from its first node's workgroup.
                let grant=data.grants.get(command as usize*crate::refinement::GRANT/4..).unwrap_or(&[]);
                let mode=grant.get(3).copied().unwrap_or(0);
                let floor=(mode&(APEX|SHED)!=0).then(||if mode&SHED==0{"apex"}else{"roots"});
                let drawn=match floor{
                    Some(_)=>if i as u32==item.nodes[0]{grant.get(if mode&SHED!=0{1}else{0}).copied().unwrap_or(0)}else{0},
                    None=>if active {indices+if why==2{support}else{0}} else {0},
                };
                let tally=counts.entry(page).or_default();
                tally[0]+=1;
                tally[1]+=active as u32;
                if why==2{counts.entry(detail).or_default()[2]+=1;}
                let id=count;
                count+=1;
                if id<from||rows.len()>=limit{continue}
                rows.push(json!({"domain":name,"node":i,"parent":(parent!=u32::MAX).then_some(parent),
                    "level":level,"command":command,"tag":item.tag,"slot":item.slot,"piece":item.piece,
                    "instance":item.instance,"page":page,"firstIndex":first,"indices":indices,
                    "supportFirst":(support>0).then_some(extra),"supportIndices":support,
                    "drawnIndices":drawn,"floor":floor,
                    "raster":if floor.is_none()&&v[0]&SW_RASTER!=0&&matches!(why,1|3){"software"}else{"hardware"},
                    "foliageDense":v[0]&FOLIAGE_DENSE!=0,
                    "detail":(detail!=0).then_some(detail),"resident":cut.committed[page as usize][1]!=0,
                    "selected":active,"destination":active.then(||destination(&data.decisions,cut.places(),i)),"projectedError":f32::from_bits(v[1]),
                    "error":node.lower[3],"bounds":[&node.lower[..3],&node.upper[..3]],
                    "reason":REASON.get(why as usize).unwrap_or(&"invalid")}));
            }
            for (&id,&[nodes,drawn,substitutions]) in &counts{
                let key=data.feedback[FIELDS+id as usize];
                let row=pages.entry(id).or_insert_with(||[0u32;5]);
                row[0]+=nodes;row[1]+=drawn;row[2]+=substitutions;row[3]=key.max(row[3]);
                row[4]=cut.committed[id as usize][1];
            }
        }
        let mut resident_bytes=0usize;
        let mut page_rows=vec![];
        let mut misses=0;
        for page in &manifest.pages{
            let id=page.id;
            let [nodes,drawn,substitutions,key,resident]=pages.get(&id).copied().unwrap_or([0,0,0,0,geo.resident.contains(&id) as u32]);
            if resident!=0{resident_bytes+=page.bytes;}
            if key>=0x80000000{misses+=1;}
            page_rows.push(json!({"id":id,"name":page.name,"bytes":page.bytes,"digest":page.digest,
                "resident":resident!=0,"nodes":nodes,"selected":drawn,"substitutions":substitutions,
                "request":if key>=0x80000000{"missing"}else if key!=0{"prefetch"}else{"none"},
                "projectedError":f32::from_bits(key&0x7fffffff)}));
        }
        let models=geo.visuals.as_ref().map_or(&[][..],|v|v.proxies());
        let fingerprint=world::fingerprint(&(&manifest.proxies,models));
        Ok(json!({"domains":domains,"pages":page_rows,"clusters":rows,"count":count,"offset":from,"omitted":count.saturating_sub(rows.len()),
            "frame":self.frames,"valid":errors.is_empty(),"errors":errors,"selected":selected,"pageMisses":misses,
            "residentPageBytes":resident_bytes,"geometryBufferBytes":geo.gpu_bytes(),"cutBufferBytes":capacity,
            "proxies":{"count":manifest.proxies.len()+models.len(),"digest":fingerprint},
            "residency":geo.visuals.as_ref().map(|v|v.residency_report()),
            "conventional":manifest.visuals.conventional,"advice":crate::refinement::advice(&manifest.visuals)}))
    }
}
#[wasm_bindgen]
impl Renderer {
    /// Inspect the last submitted draw without advancing camera, LOD or game state.
    #[wasm_bindgen(js_name=clusterSnapshot)]
    pub async fn cluster_snapshot(&self,start:Option<u32>,limit:Option<u32>)->JsResult<String>{
        Ok(self.cluster_summary(start.unwrap_or(0) as usize,limit.unwrap_or(4096).min(8192) as usize).await?.to_string())
    }
    /// Pages that left residency, or found no room, since the last call.
    /// A streaming client drops them from its fetched set so the cut can
    /// request them again.
    pub fn released(&mut self)->Vec<u32>{
        std::mem::take(&mut self.steady.world.released)
    }
    /// For a still: forget what the last view did to the error scale, so that a
    /// picture does not depend on the one before it.
    #[cfg(not(target_arch="wasm32"))]
    pub fn fresh_view(&mut self){
        let world=&mut self.steady.world;
        world.instances.cuts.iter_mut().chain(world.visuals.iter_mut().flat_map(|v|v.cuts.iter_mut())).for_each(|c|c.afresh());
    }
    /// How far the models' clusters are from their pixel error. 1 is as asked.
    #[cfg(not(target_arch="wasm32"))]
    pub fn error_scale(&self)->f32{
        self.steady.world.visuals.as_ref().and_then(|v|v.cuts.as_ref()).map_or(1.,|c|c.scale())
    }
    /// For a still: whether the last frame was drawn at another level of detail
    /// than the one before it, or shadows are left that do not follow it yet.
    pub fn settling(&self)->bool{
        let cut=self.steady.world.visuals.as_ref().is_some_and(|v|v.cuts.is_some());
        let plan=&self.steady.local.plan;
        cut&&!plan.detail.rests||plan.waiting>0
    }
    /// Whether the bounce light has not come to rest after a frame drawn with `settle`.
    #[wasm_bindgen(js_name=lightSettling)]
    pub fn light_settling(&self)->bool{self.steady.transport.settling()}
    /// Lower the shared cut output of every clustered domain for a test, or
    /// restore it with no argument. Returns each domain's limit in indices.
    #[wasm_bindgen(js_name=cutBudget)]
    pub fn cut_budget(&mut self,indices:Option<f64>)->Vec<f64>{
        let limit=indices.map(|n|n.clamp(0.,u32::MAX as f64) as usize);
        let world=&mut self.steady.world;
        world.instances.cuts.iter_mut().chain(world.visuals.iter_mut().flat_map(|v|v.cuts.iter_mut()))
            .map(|c|c.limit(limit) as f64).collect()
    }
    /// Lower the clustered page ceiling for a test, or restore the profile
    /// budget with no argument. Returns the ceiling in bytes. Eviction
    /// follows at the next frame.
    #[wasm_bindgen(js_name=geometryBudget)]
    pub fn geometry_budget(&mut self,bytes:Option<f64>)->f64{
        let limit=bytes.map(|b|b.clamp(0.,usize::MAX as f64) as usize);
        self.steady.world.visuals.as_mut().and_then(|v|v.residency.as_mut())
            .map_or(0.,|r|r.set_limit(limit) as f64)
    }
}

#[cfg(test)]
mod tests{
    use super::*;

    /// A root refined into two leaves on page 32, drawn from index 100.
    fn plan()->(Vec<Record>,Vec<Element>,Vec<[u32;2]>,Vec<u32>,Snapshot){
        let node=|mesh,tree|Record{lower:[-1.,-1.,-1.,0.],upper:[1.,1.,1.,1.25],mesh,tree};
        let records=vec![node([0,0,3,32],[u32::MAX,0,0,0]),node([32,0,6,0],[0,0,0,1]),node([32,6,6,0],[0,0,0,1])];
        let elements=vec![Element{tag:2000,slot:0,piece:0,capacity:12,floor:[0,3],apex:vec![],nodes:[0,3],instance:Some(0),style:Default::default(),skinned:false,roots:1}];
        let mut committed=vec![[0u32;2];34];
        committed[0]=[0,1];
        committed[32]=[100,1];
        let mut extent=vec![0u32;34];
        extent[0]=u32::MAX;
        extent[32]=12;
        let mut feedback=vec![0u32;FIELDS+2*34];
        feedback[0]=2;feedback[1]=1;feedback[10]=12;feedback[12]=2;feedback[13]=1;feedback[18]=12;feedback[19]=32;feedback[22]=2;
        let snapshot=Snapshot{feedback,commands:vec![12,1,0,0,0],decisions:vec![ACTIVE,0,4,0, ACTIVE,0,3,0, ACTIVE,0,3,6, 1,12,0,0],grants:vec![12,3,0,5<<8,0,0,0,0]};
        (records,elements,committed,extent,snapshot)
    }
    fn audit(records:&[Record],elements:&[Element],committed:&[[u32;2]],extent:&[u32],s:&Snapshot)->Result<Vec<Batch>,String>{
        s.check(Plan{records,elements,committed,committed_extent:extent,output:12,places:records.len(),front:0})
    }
    fn audit_within(output:usize,records:&[Record],elements:&[Element],committed:&[[u32;2]],extent:&[u32],s:&Snapshot)->Result<Vec<Batch>,String>{
        s.check(Plan{records,elements,committed,committed_extent:extent,output,places:records.len(),front:0})
    }

    #[test]
    fn the_audit_rejects_cuts_on_evicted_aliased_or_shrunken_pages(){
        let (records,elements,mut committed,mut extent,s)=plan();
        let spans=audit(&records,&elements,&committed,&extent,&s).unwrap();
        assert_eq!(spans,[(100..106,0..1),(106..112,0..1)]);
        // The page was evicted before this cut was prepared.
        committed[32]=[0,0];
        assert!(audit(&records,&elements,&committed,&extent,&s).unwrap_err().contains("refinement state"));
        committed[32]=[100,1];
        // A later page reused part of the range while 32 was still live.
        committed[33]=[104,1];
        extent[33]=9;
        assert!(audit(&records,&elements,&committed,&extent,&s).unwrap_err().contains("share index storage"));
        committed[33]=[112,1];
        audit(&records,&elements,&committed,&extent,&s).unwrap();
        // A stale address whose allocation no longer covers the node.
        extent[32]=6;
        assert!(audit(&records,&elements,&committed,&extent,&s).unwrap_err().contains("allocation"));
    }

    #[test]
    fn the_audit_accepts_shed_and_apex_floors_and_rejects_misplaced_ones(){
        let (records,mut elements,committed,extent,mut s)=plan();
        // Over budget: the element sheds to its three-index floor.
        s.grants=vec![12,3,0,5<<8|SHED,0,0,0,0];
        s.commands=vec![3,1,0,0,0];
        s.feedback[10]=3;s.feedback[17]=1;s.feedback[19]=0;s.feedback[22]=1;
        assert_eq!(audit_within(8,&records,&elements,&committed,&extent,&s).unwrap(),[(0..3,0..1)]);
        // Shedding inside the served buckets is a wrong allocation.
        s.feedback[19]=6;
        assert!(audit_within(8,&records,&elements,&committed,&extent,&s).unwrap_err().contains("arguments"));
        s.feedback[19]=0;
        // Shedding when everything fit is a wrong allocation as well.
        assert!(audit(&records,&elements,&committed,&extent,&s).unwrap_err().contains("shared output"));
        // Far away, an apex level stands in for the whole cut, never
        // without one, and draws that level's range.
        s.grants=vec![3,3,0,5<<8|APEX,0,0,0,0];
        s.feedback[17]=0;s.feedback[16]=1;
        assert!(audit_within(8,&records,&elements,&committed,&extent,&s).is_err());
        elements[0].apex=vec![[0,6,6],[0,0,3]];
        s.grants=vec![3,3,0,1<<13|5<<8|APEX,0,0,0,0];
        s.feedback[18]=3;s.feedback[19]=32;
        assert_eq!(audit_within(8,&records,&elements,&committed,&extent,&s).unwrap(),[(0..3,0..1)]);
        // Over budget, a finer level gives way to the floor like a cut.
        s.grants=vec![6,3,0,5<<8|APEX|SHED,0,0,0,0];
        s.feedback[16]=0;s.feedback[17]=1;s.feedback[18]=6;s.feedback[19]=0;
        assert_eq!(audit_within(5,&records,&elements,&committed,&extent,&s).unwrap(),[(0..3,0..1)]);
        s.feedback[16]=1;s.feedback[17]=0;s.feedback[18]=3;s.feedback[19]=32;
        // A level whose count differs from the grant's is a wrong choice.
        s.grants=vec![3,3,0,5<<8|APEX,0,0,0,0];
        assert!(audit_within(8,&records,&elements,&committed,&extent,&s).is_err());
    }

    #[test]
    fn the_audit_verifies_hybrid_hardware_and_software_visbuffer_cuts(){
        let (records,elements,committed,extent,mut s)=plan();
        // Route leaf 2 (6 indices) to SW visbuffer while leaf 1 (6 indices) stays on HW.
        // Total demand is 12 (HW 6 + SW 6); HW compacted command draws 6 indices.
        s.decisions=vec![ACTIVE,0,4,0, ACTIVE,0,3,0, ACTIVE|SW_RASTER,0,3,0, 1,6,6,0];
        s.grants=vec![12,3,0,5<<8,0,0,0,6];
        s.commands=vec![6,1,0,0,0];
        s.feedback[10]=6;s.feedback[18]=12;
        s.feedback[20]=1;s.feedback[21]=6;s.feedback[22]=1;
        let spans=audit(&records,&elements,&committed,&extent,&s).unwrap();
        assert_eq!(spans,[(100..106,0..1),(106..112,0..1)]);
        // Route both leaves to SW visbuffer: total demand is 12, HW draws 0, SW draws 12.
        s.decisions=vec![ACTIVE,0,4,0, ACTIVE|SW_RASTER,0,3,0, ACTIVE|SW_RASTER,0,3,0, 1,0,12,0];
        s.grants=vec![12,3,0,5<<8,0,0,0,12];
        s.commands=vec![0,1,0,0,0];
        s.feedback[10]=0;s.feedback[13]=0;s.feedback[18]=12;
        s.feedback[20]=2;s.feedback[21]=12;s.feedback[22]=0;
        let spans=audit(&records,&elements,&committed,&extent,&s).unwrap();
        assert_eq!(spans,[(100..106,0..1),(106..112,0..1)]);
        // When total demand (12) exceeds budget (8), SW clusters shed cleanly to the 3-index HW floor.
        s.grants=vec![12,3,0,5<<8|SHED,0,0,0,12];
        s.commands=vec![3,1,0,0,0];
        s.feedback[10]=3;s.feedback[13]=1;s.feedback[17]=1;s.feedback[18]=12;s.feedback[19]=0;
        s.feedback[20]=0;s.feedback[21]=0;s.feedback[22]=1;
        assert_eq!(audit_within(8,&records,&elements,&committed,&extent,&s).unwrap(),[(0..3,0..1)]);
        // Mismatched SW cluster counter must be rejected.
        s.feedback[20]=1;
        assert!(audit_within(8,&records,&elements,&committed,&extent,&s).is_err());
    }
}
