// Read only the sealed game. Capture six raw views before building a separate
// contact sheet in a second page. No DOM, overlays or post-processing in game.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {pathToFileURL} from 'node:url'
import path from 'node:path'

const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const dir=path.resolve(process.argv[2])
const load=async key=>JSON.parse(await readFile(path.join(dir,key+'.json')))
const receipt=await load('preview'),input=await load('inputs'),collection=await load('collection')
const compact=process.argv.includes('--compact')
const width=compact?924:1400,height=compact?726:1100
const dest=path.join(dir,compact?'compact':'standard')
const root=path.resolve(dir,receipt.export),client='app-'+receipt.build
const report={sdk:receipt.sdk,build:receipt.build,source:receipt.source,width,height,frames:[]}
const keyFor=a=>createHash('sha256').update(a).digest('hex')
const headers=['Intact','Exploded','Clusters','Anchors','Interiors','Collision']
const notes=[
 receipt.partCount+' prepared fragments',
 'Separation along collection and region axes',
 Object.keys(collection.clusters).length+' authored clusters',
 Object.keys(input.anchors).length+' fixed pieces · '+input.graph.length+' connections',
 'Exposed cut surfaces · ghosted exterior',
 'Body boxes · mass centres in gold'
]
assert.equal(receipt.source,input.collection)
assert.equal(receipt.source,collection.hash)
await mkdir(dest,{recursive:true})
async function review(browser,frames){
  const page=await browser.newPage({viewport:{width:1728,height:1148}})
  const heading=collection.id.replaceAll('-',' ').replace(/^./,x=>x.toUpperCase())
  await page.setContent(`<!doctype html><meta charset="utf-8"><style>
  *{box-sizing:border-box;margin:0}
  body{font:16px system-ui;background:#0f1c23;color:#d8e7ec;padding:26px 36px}
  header,h2{display:flex;align-items:center;justify-content:space-between}
  header{margin-bottom:24px}h1{font:500 39px Georgia,serif;color:#f6efdb}
  h2{font:500 24px Georgia,serif;margin:10px 0 6px}
  small{color:#dcc28d;font:14px system-ui;letter-spacing:.11em;text-transform:uppercase}
  main{display:grid;grid-template-columns:repeat(3,1fr);gap:27px 15px}
  img{width:100%;display:block}span{font-size:15px;color:#a9bbc4}
  footer{color:#b0c9d4;margin-top:22px;font-size:14px;display:flex;justify-content:space-between}
  </style><header><h1></h1><small>OuterEngine · Destruction · WebGPU</small></header>
  <main></main><footer><div>One collection &nbsp; / &nbsp; Fixed camera and lighting</div><div>Build ${receipt.build}</div></footer>`)
  await page.locator('h1').evaluate((el,label)=>el.textContent=label,heading+'    /    Assembly study')
  for(const [i,f] of frames.entries()){
    const url='data:image/png;base64,'+(await readFile(path.join(dest,f.view+'.png'))).toString('base64')
    await page.evaluate(async({url,i,title,note})=>{
      const block=document.createElement('article'),img=new Image()
      img.src=url;await img.decode()
      const h=document.createElement('h2'),n=document.createElement('small'),caption=document.createElement('span')
      h.textContent=title;n.textContent='0'+(i+1);caption.textContent=note
      h.append(n);block.append(img,h,caption);document.querySelector('main').append(block)
    },{url,i,title:headers[i],note:notes[i]})
  }
  await page.screenshot({path:path.join(dest,'sheet.png'),fullPage:true})
  await page.close()
}
await fixture(async(page,errors)=>{
 report.browser=page.context().browser().version()
 await page.evaluate(async commands=>{
   await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
   for(const cmd of commands)g.command(JSON.stringify(cmd))
 },receipt.commands)
 for(const probe of receipt.views){
    const obs=await page.evaluate(async tick=>{
       g.advance(tick-g.tick())
       if(g.tick()!==tick)throw Error(g.status())
       const digest=g.digest(),state=JSON.parse(g.ledger()).play.state
       const camera=JSON.parse(g.game_camera(1))
       await draw({...camera,cut:true,clearGi:true,alpha:1,jitter:false,seconds:2},12)
       if(g.digest()!==digest)throw Error('Inspecting the scene advanced simulation')
       const s=JSON.parse(r.report())
       return {tick,digest,state,camera,profile:s.profile,frame:s.frame,device:s.device,
               visuals:s.geometry.visuals,lights:s.lighting,memoryEstimate:s.memoryEstimate}
    },probe.tick)
    assert.equal(obs.digest,probe.digest)
    assert.equal(obs.profile,compact?'compact':'standard')
    assert.equal(obs.state.view,probe.view)
    assert(obs.visuals.visible>0)
    if(report.frames.length)assert.deepEqual(obs.camera,report.frames[0].camera)
    const png=await page.screenshot({path:path.join(dest,probe.view+'.png')})
    report.frames.push({view:probe.view,...obs,sha256:keyFor(png)})
    console.log(probe.view,obs.frame,obs.visuals.visible,obs.visuals.triangles)
 }
 report.errors=errors
 await writeFile(path.join(dest,'capture.json'),JSON.stringify(report,null,2))
 assert.equal(new Set(report.frames.map(f=>f.sha256)).size,6)
 await review(page.context().browser(),report.frames)
},{root,client,content:client,width,height,compact})
