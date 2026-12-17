// Headless WebGPU measurements for shaded foliage with the remaining scene
// present. Accept any target entity and camera list, or tests/foliage.mjs rows.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {createRequire} from 'node:module'
import {fixture} from './harness.mjs'

const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const opts=Object.fromEntries(process.argv.slice(2).map(k=>k.replace(/^--/,'').split('=')))
const client=opts.client??'client',content=opts.content??'demo',root=path.resolve(opts.root??'target')
const width=Number(opts.width??960),height=Number(opts.height??540),compact=opts.compact==='1'
const profile=compact?'compact':'standard',out=opts.out??'target/foliage-light-'+profile
const file=path.resolve(opts.cameras??'target/foliage-report/'+profile+'.json')
const json=f=>JSON.parse(fs.readFileSync(f))
const source=json(file)
const rows=Array.isArray(source)?source:source.results[0].stages.find(s=>s.name==='all').rows
const ids=(opts.ids??(Array.isArray(source)?rows.map((_,i)=>i).join(','):'2,15,16,17,18,30')).split(',').map(Number)
const zooms=(opts.zoom??'0,.32').split(',').map(Number)
const expected=opts.baseline?json(path.join(opts.baseline,'report.json')):null
const sha=b=>createHash('sha256').update(b).digest('hex')
const report={client,content,width,height,compact,wasm:sha(fs.readFileSync(path.join(root,client,'player_bg.wasm'))),results:[]}
const views=[]
for(const ix of ids){
  assert(Number.isInteger(ix)&&ix>=0&&ix<rows.length,'Missing camera at '+ix)
  const {eye,target,fov=46,tag,k=ix,slot=0,seconds=0,wind=1.55,name='view'}=rows[ix]
  assert(/^[A-Za-z0-9_-]+$/.test(name)&&Number.isInteger(k)&&Number.isInteger(tag)&&tag>0)
  for(const zoom of zooms){
    assert(Number.isFinite(zoom)&&zoom>=0&&zoom<1)
    const position=eye.map((c,i)=>c+(target[i]-c)*zoom)
    const point=target.map((c,i)=>c+(i===1&&zoom>0?1.15:0))
    views.push({tag,slot,stem:name+'-'+k+'-'+Math.round(zoom*100),lens:{eye:position,target:point,fov,seconds,wind,alpha:1,audit:true,jitter:false,cut:true,clearGi:true,fog:1.35}})
  }
}

assert.equal(new Set(views.map(v=>v.stem)).size,views.length,'Choose cameras with unique name, bearing and zoom')
fs.mkdirSync(out,{recursive:true})
await fixture(async(page,errors)=>{
  for(const state of ['low','fine']){
    if(state==='fine')await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id)})
    for(const {tag,slot,lens,stem} of views){
      const stats=await page.evaluate(async ({tag,lens,n})=>{
        await draw({...lens,debug:4,mask:[0,0,0,0]})
        const ids=await r.objectIds()
        const {sight}=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','materialIds'],isolate:false}))
        const words=new Uint32Array(sight.buffer,sight.byteOffset,sight.byteLength/4)
        let run=[],last=0,start=0
        for(let i=0;i<ids.length;i++){
          const value=ids[i]===tag&&words[4*i]===tag?words[4*i+1]:0
          if(value!==last){
            if(last)run.push([start,i,last-1])
            start=i;last=value
          }
        }
        if(last)run.push([start,ids.length,last-1])
        const dt=await draw(lens,n)
        const {geometry,internal,gpu}=JSON.parse(r.report())
        return {dt,geometry,internal,gpu,run,digest:g.digest()}
      },{tag,lens,n:Number(opts.frames||8)})
      const {run,...data}=stats,id=state+'-'+stem
      const png=await page.screenshot({path:out+'/'+id+'.png'})
      const {data:colors}=PNG.sync.read(png)
      const [w,h]=stats.internal
      const chunks={}
      for(let [a,b,j] of run){
        let t=chunks[j]??=( {rgb:[0,0,0],l:0,lsq:0,min:255,max:0,n:0} )
        for(let p=a;p<b;p++){
          let idx=(Math.floor((p%w+.5)*width/w)+width*Math.floor((Math.floor(p/w)+.5)*height/h))*4
          let rgb=[colors[idx],colors[idx+1],colors[idx+2]], lum=rgb[0]*.2126+rgb[1]*.7152+rgb[2]*.0722
          for(let c=0;c<3;c++)t.rgb[c]+=rgb[c]
          t.l+=lum;t.lsq+=lum*lum;t.min=Math.min(t.min,lum);t.max=Math.max(t.max,lum);t.n++
        }
      }
      const fmt=x=>Math.round(x*10)/10
      const summary=Object.entries(chunks).map(([j,t])=>[j,t.n,...t.rgb.map(x=>fmt(x/t.n)),fmt(t.l/t.n),fmt(Math.sqrt(t.lsq/t.n-(t.l/t.n)**2))])
      console.log(id,JSON.stringify(summary))
      report.results.push({id,state,tag,slot,lens,...data,chunks,summary,sha256:sha(png),idMaskSha:sha(JSON.stringify(run))})

      if(expected){
        const baseline=expected.results[report.results.length-1],result=report.results.at(-1)
        for(const key of ['id','tag','lens','digest','internal','idMaskSha']){
          assert.deepEqual(result[key],baseline[key],id+' '+key)
        }
        for(const key of ['directInstancedTriangles','visibleInstances','fineInstances','residentVertices','residentIndices','bytes']){
          assert.equal(result.geometry[key],baseline.geometry[key],id+' '+key)
        }
      }
    }
  }
  if(expected)assert.equal(report.results.length,expected.results.length)
  assert.deepEqual(errors,[])
},{width,height,compact,root,client,content})
fs.writeFileSync(path.join(out,'report.json'),JSON.stringify(report,null,2)+'\n')
