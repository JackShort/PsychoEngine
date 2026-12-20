// Capture through the sealed WebGPU renderer. DOM is used only by the
// inspection report after all component images have been saved unmodified.
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import {pathToFileURL} from 'node:url'
import path from 'node:path'
import assert from 'node:assert/strict'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const out=path.resolve(process.argv[2]), file=p=>path.join(out,p)
const book=JSON.parse(await readFile(file('species.json')))
const width=768,height=768
const views=['front','oblique','overhead','close','underside']
function preview(row,view){
  const [x,,z]=row.at
  const {min,max}=row.bounds,h=max[1]
  const center=[x+(max[0]+min[0])*.5,h*.5,z+(max[2]+min[2])*.5]
  const near=.3+.75*row.age
  const [eye,target,fov]=({
    front:[[x+6,10,z+34],[center[0],10.7,center[2]],44],
    oblique:[[x+25,15,z+25],[center[0],10.7,center[2]],44],
    overhead:[[x+1,42,z+.3],[x,2,z],56],
    close:[[x+3*near,1.78*near,z+4.6*near],[x,Math.min(5,h*.24),z],58],
    underside:[[x-2.3*near,1.48*near,z+3*near],[x+2*near,.8*h,z],85]
  })[view]
  return {eye,target,fov}
}
async function sheet(page,rows,tag,dest){
  const doc=await page.context().browser().newPage({viewport:{width:1596,height:160+rows.length*291}})
  const headers=['Specimen','Front','Oblique','Crown','Bark','Below']
  const head=tag==='rim'?'Backlight':'Side light'
  await doc.setContent(`<!doctype html><meta charset="utf-8"><style>
  *{box-sizing:border-box;margin:0} body{color:#eef2e8;background:#14221e;font:17px system-ui;padding:23px}
  main{display:grid;grid-template-columns:116px repeat(5,280px);gap:8px}
  h1{font:500 36px Georgia,serif;padding-bottom:10px}header{display:flex;align-items:center;justify-content:space-between}
  p{color:#bbcbab;font-size:15px}strong{padding:10px 0;font-weight:600;color:#cfdfca}
  div{display:grid;align-content:center;gap:8px}span{color:#c1df8b;font-size:23px}
  small{line-height:1.45;color:#bccdc5;font-variant-numeric:tabular-nums}
  img{width:280px;height:280px}
  </style><header><h1>Valley oak &nbsp;·&nbsp; ${head}</h1><p>Seed 42 &nbsp; / &nbsp; Common scale in the first three columns &nbsp; / &nbsp; Browser WebGPU</p></header>
  <main>${headers.map(x=>'<strong>'+x+'</strong>').join('')}</main>`)
  for(const row of rows){
    const data=await Promise.all(views.map(async view=>'data:image/png;base64,'+(await readFile(path.join(dest,row.id+'-'+view+'.png'))).toString('base64')))
    await doc.evaluate(async({row,data})=>{
      const parent=document.querySelector('main'),entry=document.createElement('div')
      entry.innerHTML='<span>Oak '+(row.variant+1)+'</span><small>Age '+row.age.toFixed(1)+'<br>'+row.bounds.max[1].toFixed(1)+' m<br>'+row.triangles.toLocaleString()+' tris</small>'
      parent.append(entry)
      for(const src of data){
        const img=new Image()
        img.src=src
        await img.decode()
        parent.append(img)
      }
    },{row,data})
  }
  await doc.screenshot({path:path.join(dest,'sheet.png'),fullPage:true})
  await doc.close()
}
for(const e of book.exports){
  const client='app-'+e.build,dest=file(e.light)
  await mkdir(dest,{recursive:true})
  const measurements=[]
  await fixture(async page=>{
    await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      
    })
    for(const row of book.specimens){
      await page.evaluate(tick=>{
        g.advance(tick-g.tick())
        if(g.tick()!==tick)throw Error(g.status())
      },row.tick)
      for(const view of views){
        const cam=preview(row,view)
        const data=await page.evaluate(async camera=>{
          const digest=g.digest()
          await draw({...camera,seconds:2,alpha:1,cut:true,clearGi:true,jitter:false},8)
          const s=JSON.parse(r.report())
          if(g.digest()!==digest)throw Error('Inspection changed the game')
          return {tick:g.tick(),digest,frame:s.frame,device:s.device,profile:s.profile,
             visuals:s.geometry.visuals,memory:s.memoryEstimate}
        },cam)
        const png=await page.screenshot({path:path.join(dest,row.id+'-'+view+'.png')})
        measurements.push({id:row.id,view,cam,...data,sha256:createHash('sha256').update(png).digest('hex')})
      }
      console.log(e.light,row.id,row.age,measurements.at(-1).visuals.surfaceFamilies)
    }
    assert.equal(new Set(measurements.map(x=>x.digest)).size,book.specimens.length)
    assert.equal(new Set(measurements.map(x=>x.sha256)).size,measurements.length)
    assert(measurements.some(r=>r.visuals.surfaceFamilies.foliage>0))
    await writeFile(path.join(dest,'capture.json'),JSON.stringify({version:page.context().browser().version(),build:e.build,
      frames:measurements},null,2))
    await sheet(page,book.specimens,e.light,dest)
  },{root:e.export,client,content:client,width,height})
}
