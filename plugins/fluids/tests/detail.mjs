// Step a sealed detailed scene and prove what the plugin promises about it:
// drawing never changes the game, storage is a function of the committed
// ticks alone, and the detailed picture follows the committed solver.
import assert from 'node:assert/strict'
import {readFile,writeFile} from 'node:fs/promises'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'
const root=resolve(process.argv[2]),compact=process.argv[3]==='compact'
const {fixture}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const read=async name=>JSON.parse(await readFile(resolve(root,name+'.json')))
const author=await read('author'),client='app-'+author.build
const tick=Number(process.env.TICK||150)

async function setup(views){
 await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
 const spare=JSON.parse(r.report()).profile==='compact'?1:0
 const frame=(view,cut=false)=>draw({...views[view],alpha:1,seconds:g.tick()/60,cut,jitter:true},1)
 const raw=(id,w,h=1,y=0)=>r.extensionData('fluids',id,0,y,w,h)
 const floats=async(...a)=>{const p=await raw(...a);return new Float32Array(p.buffer,p.byteOffset,p.byteLength/4)}
 const halves=async(...a)=>{const p=await raw(...a);return new Float16Array(p.buffer,p.byteOffset,p.byteLength/2)}
 const hex=async bytes=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',bytes))).map(v=>v.toString(16).padStart(2,'0')).join('')
 const run=async(until,pick=()=>0,cut=()=>false)=>{
   while(g.tick()<until){g.advance(1);await frame(pick(g.tick()),cut(g.tick()))}
 }
 // Everything the next update reads. Per-view scratch is left out on purpose.
 const storage=async()=>{
   const parts=[]
   for(const [id,w,h] of [['bodies',4194304,1],['ctl',3072,1],['tally',256,1],['va',512,640],['sa',512,640]])
     parts.push(await hex(await raw(id,w,h)))
   return parts.join(' ')
 }
 // Compare the detailed state with the committed packet, cell by coarse cell.
 const agree=async()=>{
   const spec=await floats('spec',2560),flow=await floats('flow',27136),ctl=await floats('ctl',3072)
   const tally=await raw('tally',256),count=new Uint32Array(tally.buffer,tally.byteOffset,64)
   const out=[]
   for(let k=0;k<2;k++){
     const s=(row,lane)=>spec[(80*k+row)*4+lane],f=(row,lane)=>flow[(848*k+row)*4+lane]
     const kind=s(0,1)
     if(!kind)continue
     const size=[0,1,2].map(i=>s(3,i)),n=[0,1,2].map(i=>f(3,i)),flat=f(0,1)===3
     const cells=n[0]*n[1]*n[2],mine=new Float64Array(cells),theirs=new Float64Array(cells)
     const at=(x,y,z)=>x+n[0]*(y+n[1]*z)
     const unit=size[0]*size[1]*size[2]/cells
     const row={kind,cells:[0,1,2].map(i=>s(4+spare,i)),reset:ctl[(96*k)*4+1],age:ctl[(96*k+4)*4+2],outside:0,bad:0}
     if(kind===2){
       const share=Math.max(1,s(1,3)),room=(spare?32768:131072)/share,one=s(12,spare)
       const body=await floats('bodies',4194304)
       let alive=0
       for(let i=0;i<room;i++){
         const o=8*(i+(share>1?k*room:0))
         if(!(body[o+3]>0))continue
         alive++
         const p=[body[o],body[o+1],body[o+2]]
         if(![...p,body[o+4],body[o+5],body[o+6],body[o+7]].every(Number.isFinite)){row.bad++;continue}
         if(p.some((v,i)=>v<-.001||v>size[i]+.001)){row.outside++;continue}
         const c=p.map((v,i)=>Math.min(n[i]-1,Math.max(0,Math.floor(v/size[i]*n[i]))))
         mine[at(c[0],flat?0:c[1],c[2])]+=one
       }
       Object.assign(row,{alive,counted:count[32*k],detailed:alive*one,committed:s(12,3)})
       for(let i=0;i<cells;i++)theirs[i]=f(17+2*i,3)===0?f(16+2*i,3)*(flat?unit/size[1]:unit):0
     }else{
       const g=row.cells,half=k*(Math.max(1,s(1,3))-1)*320,columns=Math.floor(512/g[0])
       const q=await halves('sa',512,640)
       let hottest=0
       for(let z=0;z<g[2];z++)for(let y=0;y<g[1];y++)for(let x=0;x<g[0];x++){
         const px=x+(z%columns)*g[0],py=half+y+Math.floor(z/columns)*g[1],o=4*(px+512*py)
         if(![q[o],q[o+1],q[o+2],q[o+3]].every(Number.isFinite)){row.bad++;continue}
         hottest=Math.max(hottest,q[o+1])
         const c=[x,y,z].map((v,i)=>Math.floor((v+.5)/g[i]*n[i]))
         mine[at(...c)]+=Math.max(0,q[o])*size[0]*size[1]*size[2]/(g[0]*g[1]*g[2])
       }
       row.hottest=hottest
       for(let i=0;i<cells;i++)theirs[i]=f(17+2*i,3)===0?Math.max(0,f(16+2*i,3))*unit:0
     }
     const sum=a=>a.reduce((x,y)=>x+y,0),a=sum(mine),b=sum(theirs)
     const middle=(w,t)=>[0,1,2].map(i=>{let m=0;for(let j=0;j<cells;j++){const c=[j%n[0],Math.floor(j/n[0])%n[1],Math.floor(j/n[0]/n[1])][i];m+=w[j]*(c+.5)/n[i]}return t?m/t:0})
     let both=0
     for(let i=0;i<cells;i++)both+=Math.min(mine[i]/(a||1),theirs[i]/(b||1))
     const p=middle(mine,a),q=middle(theirs,b)
     // Shared part of both distributions, and the distance between their
     // centres as a share of the region's size.
     Object.assign(row,{mine:a,theirs:b,overlap:both,offset:Math.hypot(...p.map((v,i)=>v-q[i])),centre:p,coarse:q})
     out.push(row)
   }
   return out
 }
 window.detail={frame,run,storage,agree}
}

await fixture(async page=>{
 const problems=[]
 page.on('pageerror',e=>problems.push(e.message))
 await page.evaluate(setup,author.views)
 const out=await page.evaluate(async tick=>{
   const {frame,run,storage,agree}=window.detail,out={}
   const plain=new Map()
   // The same take without drawing gives the reference digests.
   g.reset(world.game.seed,0)
   for(const t of [tick,tick+8,tick+68]){g.advance(t-g.tick());plain.set(t,g.digest())}
   const same=label=>{if(g.digest()!==plain.get(g.tick()))throw Error('Drawing changed the game: '+label)}
   g.reset(world.game.seed,0)
   await run(tick,()=>0,t=>t<2)
   same('first pass')
   out.first=await storage()
   out.agree=await agree()
   // Paused: other views, a camera cut and repeated frames of one tick.
   await frame(0);await frame(1,true);await frame(2);await frame(0)
   out.paused=await storage()
   const save=g.save()
   // A gap of a few ticks keeps the simulation and its exact amounts.
   g.advance(8);await frame(0);same('gap')
   out.gap=await agree()
   // A long jump starts over from the committed state.
   g.advance(60);await frame(0);same('jump')
   out.jump=await agree()
   // Rewind, then load a save. Both begin from the same committed state.
   g.seek(tick);await frame(0);same('seek')
   out.seek=await agree()
   out.sought=await storage()
   g.advance(68);await frame(0)
   g.restore(save);await frame(0);same('restore')
   out.restored=await storage()
   // Replay the take with other cameras and cuts. Storage must not notice.
   g.reset(world.game.seed,0)
   await run(tick,t=>t%3,t=>t%40===0)
   same('replay')
   out.again=await storage()
   return out
 },tick)
 assert.deepEqual(problems,[])
 assert.equal(out.paused,out.first,'A paused frame, another view or a cut changed the simulation')
 assert.equal(out.again,out.first,'Replaying the same ticks gave another simulation')
 assert.equal(out.restored,out.sought,'Loading a save and rewinding disagree')
 for(const [stage,rows] of Object.entries({steady:out.agree,gap:out.gap,jump:out.jump,seek:out.seek})){
   assert(rows.length,'No detailed region')
   for(const row of rows){
     const note=stage+' '+JSON.stringify(row)
     assert.equal(row.bad,0,note)
     assert.equal(row.outside,0,note)
     assert.equal(row.reset,stage==='jump'||stage==='seek'?1:0,note)
     if(row.kind===2){
       assert(Math.abs(row.detailed-row.committed)<=.03*row.committed+.002,note)
       assert(row.overlap>(stage==='steady'||stage==='gap'?.6:.9),note)
     }else if(row.theirs>.02)assert(row.overlap>.35,note)
     assert(row.offset<.2,note)
   }
 }
 const file=resolve(root,'detail-'+(compact?'compact':'standard')+'.json')
 await writeFile(file,JSON.stringify({build:author.build,tick,...out},null,2))
 const short=rows=>rows.map(r=>`${r.kind===2?`volume ${r.detailed.toFixed(3)}/${r.committed.toFixed(3)} m3`:`smoke ${r.mine.toFixed(3)}/${r.theirs.toFixed(3)}`} overlap ${r.overlap.toFixed(2)} offset ${r.offset.toFixed(3)}`).join('; ')
 console.log(author.name,compact?'compact':'standard','steady',short(out.agree),'| gap',short(out.gap),'| jump',short(out.jump))
},{root:author.export,content:client,client,compact,width:compact?768:960,height:compact?432:540})
