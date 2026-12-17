// Fixed camera and tick. Compare the two projection filters on one instance.
// This is a private experiment, separate from an ordinary browser route.
import {fixture} from './harness.mjs'
import {mkdir,readFile,writeFile} from 'node:fs/promises'
import {strict as check} from 'node:assert'
import {createHash} from 'node:crypto'
import path from 'node:path'
const [,,folder,output=folder+'-sky']=process.argv
const json=async file=>JSON.parse(await readFile(file))
const receipt=await json(path.join(folder,'author.json'))
const root=receipt.export
const manifest=await json(path.join(root,'manifest.json'))
const client='app-'+manifest.build
const project=await json(path.join(root,client,'world.json'))
const source=project.game.environment.sky.asset
const asset=await json(path.join(receipt.project,'assets',source+'.asset.json'))
const legacy=await readFile(path.join(receipt.project,asset.source))
const hdr=await readFile(path.join(root,client,'world.sky'))
check.equal(legacy.subarray(0,4).toString(),'DME1')
check.equal(hdr.subarray(0,4).toString(),'DME2')
check.equal(manifest.files['world.sky'].sha256,createHash('sha256').update(hdr).digest('hex'))
check.equal(receipt.build,manifest.build)
const compact=process.env.PROFILE==='compact'
const width=compact?864:1152,height=compact?486:648
const frames=+process.env.SKY_FRAMES||48
await mkdir(output,{recursive:true})
const trial={build:manifest.build,profile:compact?'compact':'standard',width,height,frames,source,
    control:legacy.length,ggx:hdr.length,sha256:manifest.files['world.sky'].sha256,rows:[]}
await fixture(async(page,errors)=>{
  const scene=await page.evaluate(async({box,client})=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    const raw=await (await fetch(client+'/world.sky')).arrayBuffer()
    globalThis.filters={ggx:new Uint8Array(raw),box:Uint8Array.from(atob(box),c=>c.charCodeAt(0))}
    g.advance(16)
    const eye=JSON.parse(g.hud()).play.camera
    globalThis.cam={...eye,debug:0,seconds:16/60,alpha:1,scale:1,jitter:false,cut:false,gi:0,effects:false}
    return {camera:cam,digest:g.digest(),tick:g.tick(),gpu:JSON.parse(r.report()).device}
  },{box:legacy.toString('base64'),client})
  trial.scene=scene
  const q=(rows,col,p)=>rows.length?rows.map(r=>r[col]).sort((a,b)=>a-b)[Math.ceil(rows.length*p)-1]:null
  for(const [k,name]of ['box','ggx','ggx','box'].entries()){
    const result=await page.evaluate(async({name,frames})=>{
        r.sky(filters[name])
        await draw({...cam,cut:true,clearGi:true},28)
        const before=JSON.parse(r.report())
        r.timings()
        const first=r.frame_number()+1
        await draw(cam,frames)
        const last=r.frame_number()
        const timings=[]
        for(let i=0;i<12;i++){
           const t=r.timings()
           for(let j=0;j<t.length;j+=12)if(t[j]>=first&&t[j]<=last)timings.push([t[j],t[j+1],t[j+6]])
           if(timings.length>=frames)break
           await draw(cam,4)
        }
        return {first,last,timings,mode:before.sky.mode,bytes:before.sky.bytes,bands:before.sky.diffuseBands,digest:g.digest()}
    },{name,frames})
    check.equal(result.mode,name)
    check.equal(result.bands,name==='ggx'?3:0)
    check.equal(result.digest,scene.digest)
    if(k<2){
       await page.screenshot({path:path.join(output,name+'.png')})
       const stats=await page.evaluate(async({name,width,height})=>{
           await draw({...cam,debug:3,cut:true,clearGi:true},18)
           const px=await r.linearPixels(0,0,width,height)
           let n=0,difference=0,changed=0,luminance=0,peak=0
           const a=globalThis.specRef
           for(let i=0;i<px.length;i+=3){
              const y=px[i]*.2126+px[i+1]*.7152+px[i+2]*.0722
              if(!Number.isFinite(y))throw Error('nonfinite sample')
              if(y>0){n++;luminance+=y;peak=Math.max(peak,y)}
              if(a){
                 const d=Math.abs(px[i]-a[i])+Math.abs(px[i+1]-a[i+1])+Math.abs(px[i+2]-a[i+2])
                 difference+=d/3
                 if(d>.001)changed++
              }
           }
           if(name==='box')globalThis.specRef=px
           return {pixels:px.length/3,nonzero:n,mean:luminance/Math.max(n,1),peak,difference,changed}
       },{name,width,height})
       await page.screenshot({path:path.join(output,name+'-specular.png')})
       check.equal(stats.pixels,width*height)
       check(stats.nonzero>100)
       if(k===1)check(stats.changed>100,'missing material lighting response')
       result.specular=stats
    }
    result.gpu={samples:result.timings.length,p50:q(result.timings,1,.5),p95:q(result.timings,1,.95),forwardP50:q(result.timings,2,.5)}
    const {timings,...summary}=result
    console.log(name,summary)
    trial.rows.push(result)
  }
  check.equal(new Set(trial.rows.map(r=>r.bytes)).size,1)
  const invalid=await page.evaluate(async()=>{
     r.sky(filters.ggx)
     const shorten=filters.ggx.subarray(0,filters.ggx.length-2)
     let failure
     try{r.sky(shorten)}catch(e){failure=String(e)}
     await draw({...cam,cut:true,clearGi:true},8)
     return {failure,sky:JSON.parse(r.report()).sky,digest:g.digest()}
  })
  check.match(invalid.failure,/truncated/)
  check.equal(invalid.sky.mode,'ggx')
  check.equal(invalid.digest,scene.digest)
  trial.invalid=invalid
  check.deepEqual(errors,[])
},{root,client,content:client,width,height,compact})
await writeFile(path.join(output,'report.json'),JSON.stringify(trial,null,2))
console.log('Matched sky test passed',trial.profile,trial.build)
