// Verify GPU storage changes against a sealed earlier build. Pixels are read
// from linear radiance before temporal filtering and display transforms.
import {fixture} from './harness.mjs'
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import path from 'node:path'

const [,,before,after,out]=process.argv
const read=async (name,file)=>JSON.parse(await readFile(path.join(name,file)))
const rows=await Promise.all([before,after].map(name=>read(name,'author.json')))
const manifests=await Promise.all(rows.map(row=>read(row.export,'manifest.json')))
check.equal(rows[0].revision,rows[1].revision,'different world revisions')
for(const file of ['scenery.json','world.json','orders.psbc']){
  const [left,right]=manifests.map(m=>m.files[file]?.sha256)
  check.ok(left)
  check.equal(left,right,file)
}
const [prior,candidate]=rows.map(r=>r.build)
check.notEqual(prior,candidate)
const compare=process.env.COMPARE_PIXELS==='1'
function diff(a,b){
  check.equal(a.length,b.length)
  let different=0,max=0,above=0,relative=0,sum=0,at=-1,first=[]
  for(let i=0;i<a.length;i++){
    if(a[i]===b[i])continue
    const delta=Math.abs(a[i]-b[i])
    different++
    sum+=delta
    if(delta>max){ max=delta;at=i }
    if(delta>.001)above++
    if(first.length<3)first.push([i,a[i],b[i]])
    relative=Math.max(relative,delta/(1+Math.max(0,a[i],b[i])))
  }
  return {channels:a.length,different,above,max,relative,mean:sum/a.length,at,first}
}
const controls=JSON.parse(process.env.CONTROLS||'{}')
const result={prior,candidate,controls,revision:rows[0].revision,profiles:{},comparisons:{}}
await mkdir(out,{recursive:true})
for(const compact of [false,true]){
  const profile=compact?'compact':'standard', width=compact?832:1152, height=compact?468:648
  const runs=result.profiles[profile]=[]
  const comparisons=result.comparisons[profile]={}
  const reference=[],matched=[]
  for(const row of (compare?[...rows,...rows.slice().reverse()]:rows)){
    const client='app-'+row.build
    await fixture(async(page,errors)=>{
      if(compare)await page.exposeFunction('compareLinear',(i,encoded)=>{
        const bytes=Buffer.from(encoded,'base64')
        const pixels=new Float32Array(bytes.buffer,bytes.byteOffset,bytes.byteLength/4)
        if(!runs.length)reference.push(pixels)
        if(runs.length===1){
          matched.push(pixels)
          ;(comparisons.cross??=[]).push(diff(reference[i],pixels))
        }
        if(runs.length>1){
          const key=runs.length===2?'repeatCandidate':'repeatPrior'
          ;(comparisons[key]??=[]).push(diff(runs.length===2?matched[i]:reference[i],pixels))
        }
      })
      const data=await page.evaluate(async({width,height,controls})=>{
        const hash=async view=>Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256',view)),v=>v.toString(16).padStart(2,'0')).join('')
        for(const p of meta.pages.slice(1))await load(p.id)
        const history=[]
        for(const [advance,frames,eye,target] of [
             [0,1,[0,54,54],[0,0,6.8]],
             [120,24,[0,54,54],[0,0,6.8]],
             [11,8,[4,8,11],[4,0,3]],
             [9,8,[-7,5,11],[-10,0,3]]]){
          g.advance(advance)
          await draw({eye,target,fov:52,alpha:1,scale:1,jitter:false,gi:0,cut:!history.length,
                      seconds:g.tick()/60,...controls},frames)
          const {lighting:{probes},grid}=JSON.parse(r.report())
          const field=await r.probeField()
          if(field.length!==probes*36||!field.every(Number.isFinite))throw Error('bad probe readback')
          const pixels=await r.linearPixels(0,0,width,height)
          if(!pixels.every(Number.isFinite)||!pixels.some(x=>x>.08))throw Error('bad linear image')
          if(window.compareLinear)await compareLinear(history.length,new Uint8Array(pixels.buffer,pixels.byteOffset,pixels.byteLength).toBase64())
          history.push({frames,tick:g.tick(),digest:g.digest(),eye,target,grid,probes,
            field:await hash(field),linear:await hash(pixels)})
        }
        const {lighting:{bytes,probeStride},device}=JSON.parse(r.report())
        return {history,bytes,probeStride,device}
      },{width,height,controls})
      check.deepEqual(errors,[])
      runs.push({build:row.build,...data})
    },{width,height,compact,root:row.export,client,content:client})
  }
  console.log(profile,runs[0].bytes-runs[1].bytes,'bytes saved')
}
await writeFile(path.join(out,'parity.json'),JSON.stringify(result,null,2)+'\n')
for(const [profile,runs] of Object.entries(result.profiles)){
  check.deepEqual(runs[0].history,runs[1].history,profile)
  const {probes}=runs[1].history[0]
  check.equal(runs[0].bytes-runs[1].bytes,2*probes*((runs[0].probeStride??144)-runs[1].probeStride))
}
console.log('verified',prior,candidate)
