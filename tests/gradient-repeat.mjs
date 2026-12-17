// Check cold-page reproducibility on one device in a fixed, fully resident shot.
// node tests/gradient-repeat.mjs EXPORT OUT.json '{"camera":{},"tick":0,"roi":[0,0,128,128]}'
// Set client to a local candidate player directory to exercise an existing export.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {initFixture, openGPU, serve, observe} from './harness.mjs'

const [root,file,raw='{}']=process.argv.slice(2)
const opts=JSON.parse(raw)
const {width=800,height=450,tick=0,camera={},profile='compact',rounds=5,frames=8}=opts
const roi=opts.roi??[Math.floor(width/2)-64,Math.floor(height/2)-64,128,128]
const manifest=JSON.parse(fs.readFileSync(path.join(root,'manifest.json')))
const content='app-'+manifest.build, client=opts.client?'candidate':content
assert(['standard','compact'].includes(profile))
assert(Number.isInteger(rounds)&&rounds>=2&&rounds<=12)
assert(Number.isInteger(frames)&&frames>=1&&frames<=32)
assert(Number.isInteger(tick)&&tick>=0&&tick<=3000)
assert(roi.length===4&&roi.every(Number.isInteger)&&roi[2]>0&&roi[3]>0)
const result={build:manifest.build,width,height,roi,profile,camera,tick,frames,runs:[]}
const server=await serve(root,{fixture:true})
let browser
try{
  browser=await openGPU()
  result.browser=browser.version()
  for(let i=0;i<rounds;i++){
    const page=await browser.newPage({viewport:{width,height}})
    try{
      const errors=observe(page)
      if(opts.client){
        for(const name of ['player.js','player_bg.wasm']){
          await page.route(server.url+client+'/'+name,route=>route.fulfill({
            path:path.join(opts.client,name),contentType:name.endsWith('js')?'text/javascript':'application/wasm'}))
        }
      }
      await page.goto(server.url)
      const {adapter}=await initFixture(page,{compact:profile==='compact',width,height,client,content})
      const measured=await page.evaluate(async({camera,roi,tick,frames,profile})=>{
        for(const p of meta.pages)if(p.id!==0)await load(p.id)
        while(g.tick()<tick){
          const from=g.tick()
          g.advance(Math.min(8,tick-from))
          if(g.tick()<=from)throw Error('stalled simulation')
        }
        const state=g.digest(), rows=[]
        const hash=async pixels=>{
          if(!pixels.every(Number.isFinite)||!pixels.some(x=>x>.001))throw Error('Empty or non-finite region')
          const digest=await crypto.subtle.digest('SHA-256',pixels)
          return Array.from(new Uint8Array(digest),v=>v.toString(16).padStart(2,'0')).join('')
        }
        let resident
        for(let frame=1;frame<=frames;frame++){
          await draw({...camera,alpha:1,seconds:tick/60,scale:1,jitter:false,debug:0,audit:true,
                      cut:frame===1,clearGi:frame===1})
          const info=JSON.parse(r.report())
          if(info.frame!==frame||info.tick!==tick||g.tick()!==tick||g.digest()!==state)throw Error('Timeline changed')
          if(info.geometry.resident.length!==meta.pages.length)throw Error('Incomplete geometry')
          if(info.profile!==profile)throw Error('Unexpected rendering profile')
          for(const material of meta.materials??[]){
            const edge=profile==='compact'?256:material.detailEdge??512
            if(info.materials[material.slot]!==edge)throw Error('Incomplete material '+material.id)
          }
          const signature=JSON.stringify([info.geometry.resident,info.materials,info.internal])
          if(resident&&signature!==resident)throw Error('Residency changed')
          resident=signature
          const opaque=await hash(await r.linearPixels(...roi))
          const resolved=await hash(await r.resolvedPixels(...roi))
          rows.push({frame,opaque,resolved})
        }
        return {state,resident,rows}
      },{camera,roi,tick,frames,profile})
      assert.deepEqual(errors,[])
      result.runs.push({adapter,...measured})
    }finally{await page.close()}
  }
  result.differences=[]
  for(const [i,run] of result.runs.entries()){
    const base=result.runs[0]
    for(const label of ['resident','state','adapter'])assert.deepEqual(run[label],base[label])
    for(const {frame,opaque,resolved} of run.rows){
      const ref=base.rows[frame-1]
      if(opaque!==ref.opaque||resolved!==ref.resolved){
        result.differences.push({round:i+1,frame,opaque:opaque!==ref.opaque,resolved:resolved!==ref.resolved})
      }
    }
  }
  fs.writeFileSync(file,JSON.stringify(result,null,2)+'\n')
  assert.equal(result.differences.length,0,'Cold-page differences recorded in '+file)
  console.log('Matched',rounds,'cold pages ×',frames,'raw and resolved captures on',profile)
}finally{
  if(browser)await browser.close()
  await server.close()
}
