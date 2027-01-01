// Browser test for virtual material tiles. Supply the folder that
// tests/e2e/virtual_texturing.py prepared. The page fetches the pages the
// renderer asks for, prepares them as the decoder worker does and hands
// them back, so every step between feedback and sampling is the shipped one.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {fixture,openGPU,serve} from '../runtime/harness.mjs'

const out=path.resolve(process.argv[2])
const state=JSON.parse(fs.readFileSync(path.join(out,'state.json')))
const viewport={width:960,height:540}
// Close-ups of each wall, an oblique view along the floor and a sweep that
// needs more tiles than an RGBA8 cache holds.
const near=x=>({eye:[x,2,.9],target:[x,2,0],fov:50,jitter:false})
const views={grid:near(-2.2),smooth:near(2.2),floor:{eye:[-2.2,.35,4.6],target:[-2.2,0,.4],fov:50,jitter:false}}
const sweep=[]
for(const y of [.7,2,3.3])for(let x=-3.8;x<=3.9;x+=.5)sweep.push({eye:[x,y,.9],target:[x,y,0],fov:50,jitter:false})

// Installed once per page. Everything measured stays in the page.
function install(){
  const report=()=>JSON.parse(r.report()).virtualTexture
  const transfer={pages:0,bytes:0,prepared:0,prepareMs:0,tiles:0,peakPrepareMs:0}
  const pages=new Map()
  let prepare
  // `levels` limits which levels are served, to hold back the finest.
  async function serve({limit=4,levels=null}={}){
    prepare??=(await import('./player.js')).prepare_virtual_page
    const wanted=r.virtualRequests()
    let n=0
    for(let i=0;i+4<wanted.length&&n<limit;i+=5){
      const [slot,level,x,y,mask]=wanted.subarray(i,i+5)
      if(levels&&!levels.includes(level))continue
      const name='materials/'+slot+'-v'+level+'-'+x+'-'+y+'.mat'
      let bytes=pages.get(name)
      if(!bytes){
        const res=await fetch(name)
        if(!res.ok)throw Error('missing '+name)
        bytes=new Uint8Array(await res.arrayBuffer())
        pages.set(name,bytes);transfer.pages++;transfer.bytes+=bytes.length
      }
      const start=performance.now()
      const packet=prepare(bytes,mask,r.virtualFormat())
      const ms=performance.now()-start
      transfer.prepared++;transfer.prepareMs+=ms;transfer.peakPrepareMs=Math.max(transfer.peakPrepareMs,ms)
      transfer.tiles+=r.virtualTiles(slot,packet)
      n++
    }
    return n
  }
  // Draw until the renderer asks for nothing it is allowed to get and has
  // nothing staged. Feedback runs a few frames behind and covers the
  // screen in four, so wait for a quiet stretch.
  async function settle(camera,{feed=true,levels=null,max=1200,quiet=12}={}){
    const start=performance.now()
    let calm=0,frames=0,peakResident=0,peakCache=0
    while(frames<max){
      await draw(camera);frames++
      const served=feed?await serve({levels}):0
      const s=report()
      peakResident=Math.max(peakResident,s.residentTiles);peakCache=Math.max(peakCache,s.cacheBytes)
      calm=served===0&&s.staged===0&&(!feed||!levels&&s.missingTiles===0||levels)?calm+1:0
      if(calm>=quiet)break
    }
    return {frames,ms:performance.now()-start,peakResident,peakCache,report:report()}
  }
  async function luma(){
    const [w,h]=JSON.parse(r.report()).internal
    const p=await r.linearPixels(0,0,w,h)
    const l=new Float32Array(w*h)
    for(let i=0;i<w*h;i++)l[i]=.2126*p[3*i]+.7152*p[3*i+1]+.0722*p[3*i+2]
    return {w,h,l:Array.from(l)}
  }
  // Every page of `slots`, all tiles each, whatever feedback asks for.
  async function serveAll(slots,camera){
    prepare??=(await import('./player.js')).prepare_virtual_page
    let tiles=0
    for(const layer of report().layers.filter(l=>slots.includes(l.slot))){
      for(let level=0;level<layer.levels;level++){
        const count=(layer.edge/128)>>level,side=Math.min(4,count)
        for(let y=0;y<count/side;y++)for(let x=0;x<count/side;x++){
          const res=await fetch('materials/'+layer.slot+'-v'+level+'-'+x+'-'+y+'.mat')
          if(!res.ok)throw Error('missing page')
          const bytes=new Uint8Array(await res.arrayBuffer())
          tiles+=r.virtualTiles(layer.slot,prepare(bytes,0xffffffff,r.virtualFormat()))
          await draw(camera)
        }
      }
    }
    return tiles
  }
  // Shares of the centre that read as leaf (magenta) and as glow (cyan).
  async function cover(){
    const [w,h]=JSON.parse(r.report()).internal
    const p=await r.linearPixels(0,0,w,h)
    let leaf=0,glow=0,n=0
    for(let y=h>>2;y<h-(h>>2);y++)for(let x=w>>2;x<w-(w>>2);x++){
      const i=3*(y*w+x),[R,G,B]=[p[i],p[i+1],p[i+2]]
      if(R>1.5*G&&B>1.5*G)leaf++
      if(G>1.5*R&&B>1.5*R)glow++
      n++
    }
    return {leaf:leaf/n,glow:glow/n}
  }
  window.vt={report,serve,serveAll,settle,luma,cover,transfer}
}

// Image measures on luminance, over a centred window of a quarter of each side.
function window_(img,f=.25){
  const x0=Math.floor(img.w*f),y0=Math.floor(img.h*f),x1=img.w-x0,y1=img.h-y0
  return {x0,y0,x1,y1}
}
function stats(img,{x0,y0,x1,y1}=window_(img)){
  let sum=0,grad=0,n=0,sq=0,bad=0
  for(let y=y0;y<y1;y++)for(let x=x0;x<x1;x++){
    const v=img.l[y*img.w+x]
    if(!Number.isFinite(v)||v<=0)bad++
    sum+=v;sq+=v*v;n++
    if(x+1<x1)grad+=Math.abs(img.l[y*img.w+x+1]-v)
  }
  const mean=sum/n
  return {mean,std:Math.sqrt(Math.max(0,sq/n-mean*mean)),contrast:grad/n/mean,bad}
}
// Largest per-pixel and per-column difference of two images, each divided
// by its mean so that auto exposure drifting between captures cancels.
function compare(a,b,{x0,y0,x1,y1}=window_(a,.05)){
  const mean=img=>{let s=0,n=0;for(let y=y0;y<y1;y++)for(let x=x0;x<x1;x++){s+=img.l[y*img.w+x];n++}return s/n}
  const [ma,mb]=[mean(a),mean(b)]
  let worst=0,col=0,at=null,off=0
  for(let x=x0;x<x1;x++){
    let c=0
    for(let y=y0;y<y1;y++){
      const d=Math.abs(a.l[y*a.w+x]/ma-b.l[y*b.w+x]/mb)
      if(d>worst){worst=d;at=[x,y]}
      if(d>.02)off++
      c+=d
    }
    col=Math.max(col,c/(y1-y0))
  }
  return {worst,column:col,at,exposure:ma/mb,share:off/((x1-x0)*(y1-y0))}
}
// Grey PGM of luminance over twice the mean, for looking at failures.
function dump(name,img,scale=null){
  let s=0;for(const v of img.l)s+=v
  const k=255/(scale??2*s/img.l.length)
  const bytes=Buffer.alloc(img.w*img.h)
  for(let i=0;i<bytes.length;i++)bytes[i]=Math.max(0,Math.min(255,Math.round(img.l[i]*k)))
  fs.writeFileSync(path.join(out,name+'.pgm'),Buffer.concat([Buffer.from('P5 '+img.w+' '+img.h+' 255\n'),bytes]))
}
// Where the smooth wall's level-0 tile borders fall on screen: the wall
// spans x 0.2 to 4.2 and y 0 to 4 at z 0, u to the right and v down.
function borders(img,camera){
  const h=Math.tan(camera.fov*Math.PI/360)*camera.eye[2],aspect=img.w/img.h
  const columns=[],rows=[]
  for(let k=1;k<32;k++){
    const x=(.2+k/8-camera.eye[0])/(h*aspect)*img.w/2+img.w/2
    const y=img.h/2-(4-k/8-camera.eye[1])/h*img.h/2
    if(x>2&&x<img.w-3)columns.push(Math.round(x))
    if(y>2&&y<img.h-3)rows.push(Math.round(y))
  }
  return {columns,rows}
}
// Second differences across each border line against the image's typical
// one. A seam is a step at the border, so its ratio rises well above one.
function seams(img,lines){
  const at=(x,y)=>img.l[y*img.w+x]
  const profile=(n,m,d2)=>{const p=[];for(let i=1;i<n-1;i++){let s=0;for(let j=0;j<m;j++)s+=Math.abs(d2(i,j));p.push(s/m)}return p}
  const cols=profile(img.w,img.h,(x,y)=>at(x+1,y)-2*at(x,y)+at(x-1,y))
  const rows=profile(img.h,img.w,(y,x)=>at(x,y+1)-2*at(x,y)+at(x,y-1))
  const ratio=(p,list)=>{const typical=median(p);return Math.max(0,...list.map(i=>Math.max(p[i-2],p[i-1],p[i])/typical))}
  return {columns:ratio(cols,lines.columns),rows:ratio(rows,lines.rows),lines:lines.columns.length+lines.rows.length}
}
function difference(a,b){
  let sa=0,sb=0;for(let i=0;i<a.l.length;i++){sa+=a.l[i];sb+=b.l[i]}
  return {w:a.w,h:a.h,l:a.l.map((v,i)=>Math.abs(v/sa-b.l[i]/sb)*a.l.length)}
}
const median=v=>[...v].sort((a,b)=>a-b)[Math.floor(v.length/2)]

const checks=[]
const check=(name,pass,observed)=>{checks.push({check:name,pass:Boolean(pass),observed});console.log(pass?'pass':'FAIL',name,JSON.stringify(observed))}
const results={build:state.build,source:state.source,viewport}

async function timing(page,camera,frames=128){
  return page.evaluate(async({camera,frames})=>{
    await draw(camera,40)
    r.timings()
    const gather=[]
    for(let i=0;i<frames;i++){await draw(camera);const t=vt.report().timing;if(t?.gatherMs)gather.push(t.gatherMs)}
    await draw(camera,40)
    const rows=Array.from(r.timings())
    return {rows,gather}
  },{camera,frames}).then(({rows,gather})=>{
    const t=Array.from({length:rows.length/12},(_,k)=>rows.slice(12*k,12*k+12)).filter(t=>Number.isFinite(t[1])&&t[1]>0)
    return {samples:t.length,frameMs:median(t.map(v=>v[1])),forwardMs:median(t.map(v=>v[6])),
      p95FrameMs:[...t.map(v=>v[1])].sort((a,b)=>a-b)[Math.floor(t.length*.95)],
      gatherMs:gather.length?median(gather):null,gatherSamples:gather.length}
  })
}

// With --timing, only alternate the 512 baseline and the streamed build,
// in the order baseline, virtual, virtual, baseline, and pool the samples.
if(process.argv.includes('--timing')){
  const sessions=[]
  for(const virtual of [false,true,true,false]){
    await fixture(async page=>{
      await page.evaluate(install)
      for(const [name,camera] of Object.entries(views)){
        if(virtual)await page.evaluate(c=>vt.settle(c),camera)
        else await page.evaluate(c=>draw(c,24),camera)
        const t=await timing(page,camera,256)
        const s=JSON.parse(await page.evaluate(()=>r.report()))
        sessions.push({virtual,view:name,...t,internal:s.internal,memoryEstimate:s.memoryEstimate})
        console.log(virtual?'virtual ':'baseline',name.padEnd(6),t.frameMs.toFixed(2),t.forwardMs.toFixed(2),t.gatherMs?.toFixed(3)??'-')
      }
    },{root:virtual?state.app:state.baseline.app,client:'.',content:'.',...viewport})
  }
  // Medians of the per-session medians, by build and view.
  const pooled={}
  for(const s of sessions){
    const key=(s.virtual?'virtual':'baseline')+'.'+s.view
    pooled[key]??={frameMs:[],forwardMs:[],p95FrameMs:[],gatherMs:[],samples:0,internal:s.internal}
    for(const k of ['frameMs','forwardMs','p95FrameMs','gatherMs'])if(s[k]!=null)pooled[key][k].push(s[k])
    pooled[key].samples+=s.samples
  }
  for(const v of Object.values(pooled))for(const k of ['frameMs','forwardMs','p95FrameMs','gatherMs'])v[k]=v[k].length?v[k].reduce((a,b)=>a+b)/v[k].length:null
  fs.writeFileSync(path.join(out,'timing.json'),JSON.stringify({build:state.build,baseline:state.baseline.build,viewport,pooled,sessions},null,1)+'\n')
  console.log(JSON.stringify(pooled,null,1))
  process.exit(0)
}

// Standard profile, the device's own block format.
await fixture(async page=>{
  await page.evaluate(install)
  const run=(name,camera,options)=>page.evaluate(({camera,options})=>vt.settle(camera,options),{camera,options})
  const luma=()=>page.evaluate(()=>vt.luma())
  const shot=name=>page.screenshot({path:path.join(out,name+'.png')})
  const wall=(r,name)=>r.layers.find(l=>l.slot===state.wallSlots[name])
  const first=await page.evaluate(()=>vt.report())
  check('enabled',first.enabled&&first.feedback&&first.budgetBytes===64*1024*1024&&first.layers.length===6,
    {format:first.format,slots:first.slots,budget:first.budgetBytes,feedback:first.feedback})
  check('lazy cache',first.cacheBytes===0&&!first.allocated,first.cacheBytes)

  // A held download: feedback asks, nothing arrives, the array draws.
  const held=await run('held',views.grid,{feed:false,max:24})
  const heldImage=await luma()
  await shot('grid-held')
  check('held.requests',held.report.requestedTiles>0&&held.report.missingTiles>0&&held.report.residentTiles===0,
    {requested:held.report.requestedTiles,missing:held.report.missingTiles,misses:held.report.misses})
  check('held.drawable',stats(heldImage).bad===0&&stats(heldImage).mean>0,stats(heldImage))

  // Coarse levels only: finer tiles fall back to their resident ancestors.
  const partial=await run('partial',views.grid,{levels:[1,2]})
  const partialImage=await luma()
  check('partial.ancestors',wall(partial.report,'grid').residentLevels.every(l=>l>=1)&&partial.report.residentTiles>0,
    wall(partial.report,'grid'))
  check('partial.drawable',stats(partialImage).bad===0,stats(partialImage))

  // Everything the close-up wants.
  const grid=await run('grid',views.grid)
  const gridImage=await luma()
  await shot('grid-streamed')
  const [h,p,s]=[heldImage,partialImage,gridImage].map(i=>stats(i))
  results.grid={held:h,partial:p,streamed:s,settle:{frames:grid.frames,ms:grid.ms},report:grid.report}
  check('grid.resident',grid.report.missingTiles===0&&wall(grid.report,'grid').residentLevels.includes(0),
    {resident:grid.report.residentTiles,levels:wall(grid.report,'grid').residentLevels,frames:grid.frames})
  check('grid.detail',s.contrast>1.5*h.contrast&&p.contrast>h.contrast,{held:h.contrast,partial:p.contrast,streamed:s.contrast})
  // Crisp texels average brighter than the array, which is resampled from
  // sRGB values. The partial view sits between them.
  check('grid.colour',Math.abs(s.mean-h.mean)/h.mean<.25,{held:h.mean,partial:p.mean,streamed:s.mean})
  check('budget',grid.peakCache<=grid.report.budgetBytes&&grid.report.cacheBytes>0,{cache:grid.peakCache,budget:grid.report.budgetBytes})
  check('upload budget',grid.report.uploadedBytes<=grid.frames*grid.report.uploadBudget,
    {uploaded:grid.report.uploadedBytes,frames:grid.frames})

  // The smooth wall has no edge anywhere: against the array a seam or a
  // misplaced tile stands out, filtering error does not.
  await run('smooth-held',views.smooth,{feed:false,max:24})
  const smoothHeld=await luma()
  const smooth=await run('smooth',views.smooth)
  const smoothImage=await luma()
  await shot('smooth-streamed')
  const lines=borders(smoothImage,views.smooth)
  const seam={...compare(smoothImage,smoothHeld),streamed:seams(smoothImage,lines),held:seams(smoothHeld,lines)}
  dump('smooth-held',smoothHeld);dump('smooth-streamed',smoothImage);dump('smooth-difference',difference(smoothImage,smoothHeld),.2)
  results.smooth={seam,report:smooth.report,settle:{frames:smooth.frames,ms:smooth.ms}}
  check('smooth.resident',smooth.report.missingTiles===0&&wall(smooth.report,'smooth').residentLevels.includes(0),wall(smooth.report,'smooth'))
  // Against the array: no tile out of place. At the borders: no step.
  check('smooth.placement',seam.column<.06&&seam.worst<.3,{worst:seam.worst,column:seam.column,at:seam.at})
  check('smooth.seams',seam.streamed.lines>=10&&seam.streamed.columns<Math.max(2,1.5*seam.held.columns)&&
    seam.streamed.rows<Math.max(2,1.5*seam.held.rows),{streamed:seam.streamed,held:seam.held})

  // Oblique floor: anisotropic filtering keeps the distance free of shimmer.
  await run('floor-held',views.floor,{feed:false,max:24})
  const floorHeld=await luma()
  const floor=await run('floor',views.floor)
  const floorImage=await luma()
  await shot('floor-streamed')
  const far={x0:Math.floor(floorImage.w*.3),x1:Math.floor(floorImage.w*.7),y0:Math.floor(floorImage.h*.42),y1:Math.floor(floorImage.h*.5)}
  const nearRows={...far,y0:Math.floor(floorImage.h*.8),y1:Math.floor(floorImage.h*.95)}
  const floorStats={far:{held:stats(floorHeld,far),streamed:stats(floorImage,far)},near:{held:stats(floorHeld,nearRows),streamed:stats(floorImage,nearRows)}}
  results.floor={stats:floorStats,report:floor.report}
  check('floor.near',floorStats.near.streamed.contrast>floorStats.near.held.contrast,floorStats.near)
  check('floor.far',floorStats.far.streamed.std<=1.5*floorStats.far.held.std+.002&&
    Math.abs(floorStats.far.streamed.mean-floorStats.far.held.mean)/floorStats.far.held.mean<.1,floorStats.far)

  // GPU time with the cache filled, and the cost of the array fallback path.
  // Companions. The brick panel at a grazing angle, where its 20 mm relief
  // moves reads by up to most of a tile: relief tiles stream beside colour,
  // and every tile parallax reads was asked for, so serving every tile of
  // both layers changes nothing.
  const slots=state.panelSlots
  const layer=(r,slot)=>r.layers.find(l=>l.slot===slot)
  const graze={eye:[5.5,2,.5],target:[9.5,2,0],fov:50,jitter:false}
  // Lighting and exposure keep converging for a while after a cut. Each
  // image waits the same 120 frames, and two images of the same state that
  // far apart give the floor of what time alone changes. It falls as the
  // light settles, so it is taken before and after the comparison. Two images
  // can also agree by chance, so there is a floor: a tenth of what missing
  // tiles change.
  const calm=()=>page.evaluate(c=>draw(c,120),graze)
  // Bounced light alone reaches this wall and shimmers a little for good, so
  // one picture is the mean of eight.
  const still=async()=>{
    const sum=await luma()
    for(let i=1;i<8;i++){
      await page.evaluate(c=>draw(c,8),graze)
      const {l}=await luma()
      for(let k=0;k<l.length;k++)sum.l[k]+=l[k]
    }
    return sum
  }
  await run('bricks-held',graze,{feed:false,max:24})
  await calm()
  const heldBrick=await still()
  await shot('bricks-held')
  const brick=await run('bricks',graze)
  await calm()
  const earlierImage=await still()
  await calm()
  const brickImage=await still()
  await shot('bricks-feedback')
  check('relief.resident',layer(brick.report,slots.relief).resident>0&&layer(brick.report,slots.relief).residentLevels.includes(0),
    {colour:layer(brick.report,slots.bricks),relief:layer(brick.report,slots.relief),frames:brick.frames})
  const served=await page.evaluate(({s,c})=>vt.serveAll([s.bricks,s.relief],c),{s:slots,c:graze})
  const full=await run('bricks-full',graze)
  await calm()
  const fullImage=await still()
  await shot('bricks-full')
  await calm()
  const laterImage=await still()
  // Only the brick wall, the left of the view. The sky and the ground
  // change with time between the two runs.
  const bricksOnly={x0:Math.round(.02*fullImage.w),y0:Math.round(.05*fullImage.h),x1:Math.round(.45*fullImage.w),y1:Math.round(.95*fullImage.h)}
  const agree=compare(brickImage,fullImage,bricksOnly)
  const unstreamed=compare(heldBrick,fullImage,bricksOnly)
  const drifts=[compare(earlierImage,brickImage,bricksOnly),compare(fullImage,laterImage,bricksOnly)]
  const drift={worst:Math.max(...drifts.map(d=>d.worst)),column:Math.max(...drifts.map(d=>d.column))}
  check('parallax.agreement',agree.worst<=Math.max(1.5*drift.worst,.04)&&agree.column<=Math.max(1.5*drift.column,.012)&&
    unstreamed.worst>4*agree.worst,
    {...agree,drift,drifts,unstreamed,served,requested:brick.report.requestedTiles,resident:full.report.residentTiles})
  // The leaf card: a cutout keeps its covered share from the array to the
  // tiles, and its emissive map streams beside its colour.
  const card={eye:[11.6,2,.9],target:[11.6,2,0],fov:50,jitter:false}
  await run('card-held',card,{feed:false,max:24})
  const cardHeld={...await page.evaluate(()=>vt.cover()),...stats(await luma())}
  await shot('card-held')
  const cardRun=await run('card',card)
  const cardStreamed={...await page.evaluate(()=>vt.cover()),...stats(await luma())}
  await shot('card-streamed')
  check('cutout.cover',cardStreamed.leaf>.2&&Math.abs(cardStreamed.leaf-cardHeld.leaf)<.02,{held:cardHeld,streamed:cardStreamed})
  check('cutout.detail',layer(cardRun.report,slots.leaves).residentLevels.includes(0)&&cardStreamed.contrast>cardHeld.contrast,
    {held:cardHeld.contrast,streamed:cardStreamed.contrast,leaves:layer(cardRun.report,slots.leaves)})
  check('emissive.resident',layer(cardRun.report,slots.glow).resident>0,{glow:layer(cardRun.report,slots.glow),held:cardHeld.glow,streamed:cardStreamed.glow})
  results.companions={brick:{frames:brick.frames,ms:brick.ms,report:brick.report},agreement:agree,served,
    card:{held:cardHeld,streamed:cardStreamed,frames:cardRun.frames,ms:cardRun.ms}}

  results.timing={streamed:await timing(page,views.grid)}
  results.memory=await page.evaluate(()=>{const s=JSON.parse(r.report());return {memoryEstimate:s.memoryEstimate,materialBytes:s.materialBytes,
    tier:s.tier.virtualCacheBytes,cacheBytes:s.virtualTexture.cacheBytes,tableBytes:s.virtualTexture.tableBytes,slots:s.virtualTexture.slots,format:s.virtualTexture.format}})
  results.transfer=await page.evaluate(()=>vt.transfer)
  // The player times one picture in five.
  check('timing',results.timing.streamed.samples>=128/5-1&&results.timing.streamed.gatherMs!=null,results.timing.streamed)
},{root:state.app,client:'.',content:'.',...viewport})

// RGBA8 holds 441 tiles in the same budget, fewer than the sweep needs.
await fixture(async page=>{
  await page.evaluate(install)
  const run=(camera,options)=>page.evaluate(({camera,options})=>vt.settle(camera,options),{camera,options})
  const luma=()=>page.evaluate(()=>vt.luma())
  const home=await run(views.grid)
  const homeImage=await luma()
  let peak=0,worst=null
  for(const camera of sweep){
    const step=await run(camera,{max:400})
    peak=Math.max(peak,step.peakResident)
    if(step.report.missingTiles!==0)worst=step.report
  }
  const away=await page.evaluate(()=>vt.report())
  const back=await run(views.grid)
  const backImage=await luma()
  const again=compare(backImage,homeImage)
  dump('eviction-home',homeImage);dump('eviction-back',backImage);dump('eviction-difference',difference(backImage,homeImage),.2)
  results.eviction={home:home.report,away,back:back.report,peakResident:peak,again,transfer:await page.evaluate(()=>vt.transfer)}
  check('rgba8',away.format.startsWith('rgba8')&&away.slots===441,{format:away.format,slots:away.slots})
  check('eviction.happened',away.evictions>0,{evictions:away.evictions,uploads:away.uploads})
  check('eviction.bounded',peak<=away.slots&&away.cacheBytes<=away.budgetBytes,{peak,slots:away.slots,cache:away.cacheBytes})
  check('eviction.served',worst===null,worst&&{missing:worst.missingTiles,full:worst.cacheFull})
  // The camera's sweep moved the indirect light, so compare detail, which
  // is relative to the mean, rather than raw pixels.
  const [c0,c1]=[stats(homeImage).contrast,stats(backImage).contrast]
  check('eviction.return',back.report.missingTiles===0&&Math.abs(c1-c0)/c0<.05,{home:c0,back:c1,again})
},{root:state.app,client:'.',content:'.',...viewport,options:{textures:'rgba8'}})

// The same scene cooked at 512: the conventional path for comparison.
if(state.baseline){
  await fixture(async page=>{
    await page.evaluate(install)
    const base=await page.evaluate(()=>vt.report())
    check('baseline.off',!base.enabled&&!base.feedback,{enabled:base.enabled,feedback:base.feedback})
    await page.evaluate(c=>draw(c,24),views.grid)
    results.baseline={timing:await timing(page,views.grid),memory:await page.evaluate(()=>{const s=JSON.parse(r.report());return {memoryEstimate:s.memoryEstimate,materialBytes:s.materialBytes}}),
      image:stats(await page.evaluate(()=>vt.luma()))}
  },{root:state.baseline.app,client:'.',content:'.',...viewport})
}

// Surface imports at 4096: the terrain's ground layer and a fixed plane ask
// for their own tiles.
if(state.ground){
  await fixture(async page=>{
    await page.evaluate(install)
    const slots=state.groundSlots
    const layer=(r,id)=>r.layers.find(l=>l.slot===slots[id])
    const run=(camera,options)=>page.evaluate(({camera,options})=>vt.settle(camera,options),{camera,options})
    const shot=name=>page.screenshot({path:path.join(out,name+'.png')})
    const views={terrain:{eye:[-3,1.2,3],target:[-3,0,1.6],fov:50,jitter:false},plate:{eye:[8,1.1,.6],target:[8,0,0],fov:50,jitter:false}}
    const held=await run(views.terrain,{feed:false,max:24})
    const heldImage=stats(await page.evaluate(()=>vt.luma()))
    await shot('terrain-held')
    check('terrain.requests',held.report.requestedTiles>0&&held.report.residentTiles===0,{requested:held.report.requestedTiles})
    const terrain=await run(views.terrain)
    const terrainImage=stats(await page.evaluate(()=>vt.luma()))
    await shot('terrain-streamed')
    check('terrain.resident',terrain.report.missingTiles===0&&layer(terrain.report,'grid').residentLevels.includes(0),
      {grid:layer(terrain.report,'grid'),frames:terrain.frames})
    check('terrain.detail',terrainImage.contrast>2*heldImage.contrast,{held:heldImage.contrast,streamed:terrainImage.contrast})
    const plate=await run(views.plate)
    const plateImage=stats(await page.evaluate(()=>vt.luma()))
    await shot('plate-streamed')
    check('fixed.resident',plate.report.missingTiles===0&&layer(plate.report,'smooth').resident>0,{smooth:layer(plate.report,'smooth'),frames:plate.frames})
    results.ground={terrain:{frames:terrain.frames,ms:terrain.ms,held:heldImage,streamed:terrainImage,layer:layer(terrain.report,'grid')},
      plate:{frames:plate.frames,ms:plate.ms,image:plateImage,layer:layer(plate.report,'smooth')}}
  },{root:state.ground.app,client:'.',content:'.',...viewport})
}

// The shipped worker: it fetches and checks each page against the build
// manifest, decodes the masked tiles in its decoder worker and hands them to
// the renderer. The probe is appended to a private test response only.
function probe(){
  const handle=self.onmessage
  self.onmessage=e=>{
    if(e.data.op!=='virtual')return handle(e)
    postMessage({type:'virtual',report:JSON.parse(renderer.report()).virtualTexture,transfer:virtualPages.report(),decoder:decoders.length>0})
  }
}
async function play({build,camera}){
  const width=640,height=360,canvas=document.querySelector('canvas')
  canvas.width=width;canvas.height=height
  const surface=canvas.transferControlToOffscreen()
  const worker=new Worker('./app-'+build+'/runtime.mjs',{type:'module'})
  let current,fail,sequence=0
  const exchange=(type,data,transfer=[])=>new Promise((resolve,reject)=>{
    const timer=setTimeout(()=>reject(Error('timeout '+data.op)),30000)
    fail=reject
    current=msg=>{if(msg.type===type){clearTimeout(timer);resolve(msg)}}
    worker.postMessage(data,transfer)
  })
  const notices=[]
  worker.onerror=e=>fail(Error(e.message))
  worker.onmessage=({data:m})=>{
    if(m.type==='error'||m.type==='skip')fail(Error(m.reason||m.type))
    if(m.type==='notice')notices.push(m)
    current?.(m)
  }
  await exchange('ready',{op:'init',width,height,quality:'standard',scale:1,build,canvas:surface},[surface])
  const start=performance.now()
  const trace=[]
  for(let i=0;i<1500;i++){
    await new Promise(requestAnimationFrame)
    await exchange('frame',{op:'frame',sequence:++sequence,width,height,scale:1,speed:0,elapsed:0,camera})
    if(i%10)continue
    const v=await exchange('virtual',{op:'virtual'})
    trace.push({ms:performance.now()-start,resident:v.report.residentTiles,missing:v.report.missingTiles,fetched:v.transfer.fetched})
    if(v.report.residentTiles>0&&v.report.missingTiles===0&&!v.transfer.loading&&!v.transfer.decoding){
      worker.terminate()
      return {ms:performance.now()-start,frames:i,trace,notices,...v}
    }
  }
  worker.terminate()
  throw Error('virtual tiles did not settle '+JSON.stringify(trace.at(-1)))
}
{
  const runtime=fs.readFileSync(path.join(state.app,'runtime.mjs'),'utf8')
  const host=await serve(path.dirname(state.app),{fixture:true})
  const browser=await openGPU()
  try{
    const page=await browser.newPage({serviceWorkers:'block'})
    const errors=[]
    page.on('pageerror',e=>errors.push(String(e)))
    page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
    await page.route('**/runtime.mjs',async route=>route.fulfill({response:await route.fetch(),
      body:runtime+'\n;('+probe.toString()+')()\n'}))
    await page.goto(host.url)
    const r=await page.evaluate(play,{build:state.build,camera:views.grid})
    results.runtime={ms:r.ms,frames:r.frames,transfer:r.transfer,resident:r.report.residentTiles,uploads:r.report.uploads,
      pagesReceived:r.report.pagesReceived,format:r.report.format,trace:r.trace,notices:r.notices}
    check('runtime.settled',r.report.missingTiles===0&&r.report.residentTiles>0&&r.transfer.fetched>0&&r.transfer.decoded>0,
      {ms:Math.round(r.ms),frames:r.frames,fetched:r.transfer.fetched,bytes:r.transfer.fetchedBytes,decoded:r.transfer.decoded})
    check('runtime.clean',!errors.length&&!r.notices.length&&!r.transfer.failed,{errors,notices:r.notices,failed:r.transfer.failed})
    check('runtime.cache',r.transfer.cachedBytes<=r.transfer.limit,{cached:r.transfer.cachedBytes,limit:r.transfer.limit})
  }finally{await browser.close();await host.close()}
}

results.checks=checks
results.verdict=checks.every(c=>c.pass)?'pass':'fail'
fs.writeFileSync(path.join(out,'virtual.json'),JSON.stringify(results,null,1)+'\n')
console.log(results.verdict,'wrote',path.join(out,'virtual.json'))
assert.deepEqual(checks.filter(c=>!c.pass),[])
