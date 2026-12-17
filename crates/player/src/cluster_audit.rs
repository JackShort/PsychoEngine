//! A read-only, exact observation of the last submitted indirect draw.
//! The three buffers are copied together before mapping. Diagnostics replay
//! source spans in the same order in which the GPU packed the index list.
use super::*;
use crate::refinement::{Cuts, words};
use std::{collections::BTreeMap,ops::Range};

type Batch=(Range<u32>,Range<u32>);
const REASON:[&str;9]=["invalid","parent","fallback","leaf","refined","frustum","occluded","descendant","inactive"];

struct Snapshot {
    feedback: Vec<u32>,
    commands: Vec<u32>,
    decisions: Vec<u32>,
}
impl Snapshot {
    fn selected(&self,cuts:&Cuts)->Result<Vec<Batch>, String>{
        let mut result=Vec::with_capacity((self.feedback[0] as usize).min(cuts.records.len()));
        let mut spans=vec![0u32;cuts.elements.len()];
        let mut counts=[0u32;9];
        for (i,(node,choice)) in cuts.records.iter().zip(self.decisions.chunks_exact(4)).enumerate(){
            let [parent,index,extra,packed]=node.tree;
            let draw=&cuts.elements[index as usize];
            let reason=choice[2];
            if reason==0||reason>8{return Err(format!("Invalid cluster reason {reason} at row {i}"))}
            counts[reason as usize]+=1;
            if draw.instance.is_none(){
                if reason!=8{return Err(format!("Inactive cluster submitted at row {i}"))}
                continue
            }
            // Every active root has an explicit decision. Every refined
            // parent opens *all* its children. Other parents open none.
            let reachable=parent==u32::MAX||self.decisions[parent as usize*4+2]==4;
            if reason==8||reachable==(reason==7){return Err(format!("Uncovered or duplicate branch at row {i}"))}
            let [page,first,n,detail]=node.mesh;
            let resolved=detail!=0&&cuts.committed[detail as usize][1]!=0;
            if (reason==4&&!resolved)||(reason==2&&(detail==0||resolved))||((1..=3).contains(&reason)&&((reason==3)!=(detail==0))){
                return Err(format!("Invalid refinement state at row {i}"))
            }
            if reason>3{continue}
            let address=cuts.committed[page as usize];
            if address[1]==0{return Err(format!("Selected missing page {page}"))}
            spans[index as usize]+=n;
            let first=address[0]+first;
            let instance=draw.instance.unwrap();
            result.push((choice[3],index as usize,(first..first+n,instance..instance+1)));
            let count=packed>>8;
            if reason==2&&count!=0 {
                spans[index as usize]+=count;
                result.push((choice[3]+n,index as usize,(extra..extra+count,instance..instance+1)));
            }
        }
        result.sort_unstable_by_key(|(offset,_,_)|*offset);
        let mut ends=cuts.elements.iter().map(|v|v.first).collect::<Vec<_>>();
        for (offset,j,(indices,_)) in &result{
            if ends[*j]!=*offset{return Err(format!("Gap or overlap in indirect draw {j}"))}
            ends[*j]+=indices.len() as u32;
        }
        for (i,(draw,args)) in cuts.elements.iter().zip(self.commands.chunks_exact(5)).enumerate(){
            if spans[i]>draw.capacity||args!=[spans[i],1,draw.first,0,0]{
                return Err(format!("Invalid indirect arguments at command {i}"))
            }
        }
        let v=&self.feedback;
        if v[7]!=0||v[10]!=spans.iter().sum::<u32>()||v[0]!=counts[1]+counts[2]+counts[3]||v[13]!=spans.iter().filter(|&&n|n!=0).count() as u32||
            [v[2],v[12],v[1],v[3],v[4],v[5],v[6]]!=counts[2..]{
            return Err("Indirect command counts disagree with cluster decisions".into())
        }
        Ok(result.into_iter().map(|(_,_,span)|span).collect())
    }
}

impl Renderer {
    async fn read_cluster_cut(&self,c:&Cuts)->JsResult<Snapshot>{
        if c.frame==0{return Err(err("draw a frame before reading cluster decisions"))}
        let parts=[&c.feedback,&c.commands,&c.status];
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
        let (commands,decisions)=rest.split_at(c.commands.size()as usize);
        Ok(Snapshot{feedback:words(feedback),commands:words(commands),decisions:words(decisions)})
    }
    pub(super) async fn cluster_list(&self,c:&Cuts)->JsResult<Vec<Batch>>{
        self.read_cluster_cut(c).await?.selected(c).map_err(err)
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
            match data.selected(cut){
                Ok(_)=>selected+=data.feedback[0] as usize,
                Err(error)=>errors.push(format!("{name}: {error}")),
            }
            let mut decisions=cut.stats(&data.feedback);
            decisions["domain"]=json!(name);
            decisions["supportIndices"]=json!(cut.records.iter().zip(data.decisions.chunks_exact(4))
                .filter(|(_,v)|v[2]==2).map(|(node,_)|node.tree[3]>>8).sum::<u32>());
            decisions["gpu"]=cut.report();
            domains.push(decisions);
            capacity+=cut.bytes;
            let mut counts=BTreeMap::<u32,[u32;3]>::new();
            for (i,(node,v)) in cut.records.iter().zip(data.decisions.chunks_exact(4)).enumerate(){
                let [page,first,indices,detail]=node.mesh;
                let [parent,command,extra,packed]=node.tree;
                let level=packed&255;
                let support=packed>>8;
                let item=&cut.elements[command as usize];
                let active=matches!(v[2],1..=3);
                let tally=counts.entry(page).or_default();
                tally[0]+=1;
                tally[1]+=active as u32;
                if v[2]==2{counts.entry(detail).or_default()[2]+=1;}
                let id=count;
                count+=1;
                if id<from||rows.len()>=limit{continue}
                rows.push(json!({"domain":name,"node":i,"parent":(parent!=u32::MAX).then_some(parent),
                    "level":level,"command":command,"tag":item.tag,"slot":item.slot,"piece":item.piece,
                    "instance":item.instance,"page":page,"firstIndex":first,"indices":indices,
                    "supportFirst":(support>0).then_some(extra),"supportIndices":support,
                    "drawnIndices":if active {indices+if v[2]==2{support}else{0}} else {0},
                    "detail":(detail!=0).then_some(detail),"resident":cut.committed[page as usize][1]!=0,
                    "selected":active,"destination":active.then_some(v[3]),"projectedError":f32::from_bits(v[1]),
                    "error":node.lower[3],"bounds":[&node.lower[..3],&node.upper[..3]],
                    "reason":REASON.get(v[2] as usize).unwrap_or(&"invalid")}));
            }
            for (&id,&[nodes,drawn,substitutions]) in &counts{
                let key=data.feedback[16+id as usize];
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
            "residentPageBytes":resident_bytes,"geometryBufferBytes":geo.bytes,"cutBufferBytes":capacity,
            "proxies":{"count":manifest.proxies.len()+models.len(),"digest":fingerprint},
            "conventional":manifest.visuals.conventional}))
    }
}
#[wasm_bindgen]
impl Renderer {
    /// Inspect the last submitted draw without advancing camera, LOD or game state.
    #[wasm_bindgen(js_name=clusterSnapshot)]
    pub async fn cluster_snapshot(&self,start:Option<u32>,limit:Option<u32>)->JsResult<String>{
        Ok(self.cluster_summary(start.unwrap_or(0) as usize,limit.unwrap_or(4096).min(8192) as usize).await?.to_string())
    }
}
