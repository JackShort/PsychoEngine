// Private WebGPU player for one authoring session. Only sealed files can be
// served to the page. The worker never accepts a JavaScript program.
import {installCoverageProbe} from './live/coverage.mjs'
import net from 'node:net'
import path from 'node:path'
import fs from 'node:fs'
import {createHash} from 'node:crypto'
import {spawn} from 'node:child_process'
import {fileURLToPath} from 'node:url'
import {initFixture,listenLocal,openGPU} from '../tests/harness.mjs'

const dir=process.argv[2], channel=path.basename(dir)
let browser, active, timer, closing=false
const hash=data=>createHash('sha256').update(data).digest('hex')
const origin='http://127.0.0.1/'
async function loadScene(q){
  const {width,height,build,seal}=q
  const key=[width,height,build,seal,!!q.compact,q.candidate?.id??'sealed'].join('/')
  const warm=!!browser?.isConnected()
  if(!warm){browser=await openGPU();active=null}
  if(active?.key===key && !active.page.isClosed())return {warm,loaded:false}
  const manifest=fs.readFileSync(path.join(q.dir,'manifest.json'))
  if(hash(manifest)!==seal)throw Error('Manifest changed during preview')
  const {files}=JSON.parse(manifest)
  const candidate=new Map()
  if(q.candidate){
    if(q.candidate.parent!==seal)throw Error('Candidate belongs to a different build')
    for(const [name,id] of [['orders.psbc','code'],['world.json','world']]){
      const data=fs.readFileSync(path.join(q.work,name))
      if(hash(data)!==q.candidate[id])throw Error('Changed candidate '+name)
      candidate.set(name,data)
    }
  }
  const read=name=>{
    const f=Object.hasOwn(files,name)&&files[name]
    if(!f||f.path!=='app-'+build+'/'+name||name.includes('..'))throw Error('Invalid file '+name)
    const data=fs.readFileSync(path.join(q.dir,f.path))
    if(hash(data)!==f.sha256)throw Error('Changed file '+name)
    return candidate.get(name)??data
  }
  // Keep WebGPU resources for script and lighting edits. Rebuild the
  // deterministic simulation at the requested tick using the new bytecode.
  const signature=String(!!q.compact)+'/'+Object.entries(files).filter(([n])=>!['orders.psbc','world.json','manifest.json'].includes(n))
    .map(([n,f])=>n+'='+f.sha256).sort().join(',')
  if(active && active.signature===signature && active.width===width && active.height===height && !active.page.isClosed()){
    const changed=await active.page.evaluate(({text,code})=>{
      const next=JSON.parse(text)
      const stable=project=>{
        const copy=structuredClone(project)
        delete copy.scripts
        for(const key of ['sun','sunStrength','clouds','rain','fog','wind','exposure','dayCycle'])delete copy.game.environment[key]
        return JSON.stringify(copy)
      }
      if(stable(next)!==stable(world))return false
      const updated=new g.constructor(text,Uint8Array.from(atob(code),c=>c.charCodeAt(0)))
      const initial=updated.save()
      g.free()
      window.g=updated
      window.opening=initial
      window.world=next
      return true
    },{text:read('world.json').toString(),code:read('orders.psbc').toString('base64')})
    if(changed){
      active.key=key
      active.code=read("orders.psbc")
      return {warm,loaded:false,reloaded:true}
    }
  }
  const page=await browser.newPage({viewport:{width,height},serviceWorkers:'block'})
  try {
    await page.route('**/*',async route=>{
      const url=route.request().url()
      if(url===origin)return route.fulfill({contentType:'text/html',body:'<!doctype html><style>*{margin:0}canvas{display:block;width:100vw;height:100vh}</style><canvas></canvas>'})
      const prefix=origin+'app-'+build+'/'
      if(!url.startsWith(prefix))return route.abort()
      const name=url.slice(prefix.length)
      const file=Object.hasOwn(files,name)&&files[name]
      if(!file||file.path!=='app-'+build+'/'+name||name.includes('..'))return route.abort()
      try {
        const body=read(name)
        await route.fulfill({body,contentType:file.type})
      }catch{await route.abort().catch(()=>{})}
    })
    await page.goto(origin)
    await page.evaluate(installCoverageProbe)
    const app='app-'+build
    await initFixture(page,{width,height,client:app,content:app,scale:1,compact:!!q.compact})
    await page.evaluate(async()=>{
      for(const p of meta.pages.slice(1))await load(p.id)
      window.opening=g.save()
      window.openingLevel=g.levelStatus?JSON.parse(g.levelStatus())?.id:null
    })
    await active?.page.close()
    active={page,key,signature,width,height,code:read("orders.psbc")}
    return {warm,loaded:true}
  }catch(e){await page.close();throw e}
}
async function pose({tick,recording}){
  if(recording){
    g.restore(JSON.stringify(recording))
    if(g.digest()!==recording.digest)throw Error('Recording digest mismatch')
    if(tick>recording.ticks)throw Error('Requested tick exceeds recording')
    g.seek(tick)
  }else{
    g.restore(opening)
    if(tick)g.advance(tick)
  }
  if(g.tick()!==tick)throw Error('Run ended at '+g.tick()+', requested '+tick)
  return g.digest()
}
async function drawView({spec,tick,count,first,jitter=true,measureDraw}){
  if(tick!==g.tick())g.advance(tick-g.tick())
  if(tick!==g.tick())throw Error('Simulation ended before tick '+tick)
  if(g.levelStatus&&JSON.parse(g.levelStatus())?.id!==openingLevel)throw Error('Level changed. Use view.diagnose for a level transition.')
  const cameras=world.scene.entities.filter(e=>e.components.Camera)
  let cam
  if(spec==null||spec==='$game')cam=JSON.parse(g.game_camera(1))
  if(!cam&&typeof spec==='object'&&spec!==null)cam=spec
  if(!cam){
    const c=spec==null?cameras[0]:cameras.find(e=>e.id===spec)
    if(!c)throw Error('Unknown camera '+spec+'. Available cameras: '+cameras.map(c=>c.id).join(', '))
    cam={...c.components.Camera,eye:c.components.Transform.translation}
  }
  const {eye,target,fov=48,roll=0}=cam
  if(![eye,target].every(p=>Array.isArray(p)&&p.length===3&&p.every(Number.isFinite))||
     Math.hypot(...eye.map((x,i)=>x-target[i]))<.001||!Number.isFinite(fov)||fov<1||fov>=179||!Number.isFinite(roll))
    throw Error('Use distinct eye and target vectors with three numbers and a field of view in degrees')
  const lens={eye,target,fov,roll}
  for(let i=0;i<count;i++){
    await new Promise(requestAnimationFrame)
    const reset=first&&i===0
    if(!r.draw(g,JSON.stringify({...lens,measureDraw:measureDraw??undefined,scale:1,alpha:1,seconds:tick/60,jitter,cut:reset,clearGi:reset})))throw Error('No frame presented')
  }
  return lens
}
async function encode(work,settings){
  const adapter=fileURLToPath(new URL('../tests/cinema-encode.mjs',import.meta.url))
  const child=spawn(process.execPath,[adapter,work,work],{stdio:['pipe','pipe','ignore'],timeout:120000})
  child.stdin.on('error',()=>{})
  child.stdin.end(JSON.stringify(settings))
  let result=''
  for await(const part of child.stdout)result+=part
  const data=JSON.parse(result)
  if(!data.ok)throw Error(data.error)
  return {frames:data.frames,decoded:data.decoded,seconds:data.seconds,codec:data.video}
}
// Each series gets its own command stream and temporal state. A second
// view of a fixed tick must not generate a second simulation advance.
async function resetSeries({seed,seat=0,commands=[],state,code}){
  if(window.baseGame){
    g.free()
    window.g=baseGame
    delete window.baseGame
  }
  if(state!==undefined){
    const scene=structuredClone(world)
    if(!scene.game.play)throw Error("Changing initial state requires a scripted game")
    scene.game.play.state=state
    const next=new g.constructor(JSON.stringify(scene),Uint8Array.from(atob(code),c=>c.charCodeAt(0)))
    window.baseGame=g
    window.g=next
  }
  g.reset(seed??world.game.seed,seat)
  for(const [i,cmd] of commands.entries()){
    g.command(JSON.stringify({seat,id:'sample-'+i,...cmd}))
  }
  return {seed:seed??world.game.seed,seat}
}
async function inspectTile({ranges,queries,measureDraw}){
  const report=JSON.parse(r.report()),frame=r.frame_number(),tick=g.tick()
  const extensions=report.extensions
  const checks=[]
  for(const range of ranges){
    try{
      const {plugin,resource,offset,bytes}=range
      const data=await r.extensionData(plugin,resource,offset,0,bytes,1)
      if(data.length!==bytes)throw Error('Unexpected readback length')
      const view=new DataView(data.buffer,data.byteOffset,data.byteLength)
      checks.push({...range,frame,tick,words:Array.from({length:bytes/4},(_,i)=>view.getUint32(i*4,true))})
    }catch(error){checks.push({...range,unavailable:String(error).slice(0,140)})}
  }
  const coverage=measureDraw?await globalThis.__drawCoverage(r,report,frame,tick,measureDraw,40*1024*1024):undefined
  if(g.tick()!==tick||r.frame_number()!==frame)throw Error('Counter readback crossed a presentation')
  const selected=new Set(ranges.map(r=>r.plugin))
  // Keep the measured pass even beyond the summary limit. Preserve
  // original execution order and the existing four by sixteen bound.
  function retain(rows,max,wanted){
    if(rows.length<=max)return rows
    const requested=rows.findIndex(wanted)
    return requested<max?rows.slice(0,max):[...rows.slice(0,max-1),rows[requested]]
  }
  const owners=(extensions?.packages??[]).filter(p=>!selected.size||selected.has(p.id)||p.id===coverage?.plugin)
  const passes=retain(owners,4,p=>p.id===coverage?.plugin).map(p=>({
    id:p.id,bytes:p.bytes,truncated:p.passes.length>16,passes:retain(p.passes,16,x=>p.id===coverage?.plugin&&x.order===coverage?.order).map(x=>({
      name:x.name,executed:x.executed,gpuMs:x.timing?.gpu??null,sampleFrame:x.timing?.frame??null,
      ...(x.stage==="draw"?{vertices:x.vertices,instances:x.instances,instanceRows:x.instanceRows,
        vertexRows:x.vertexRows,verticesPerInstance:x.verticesPerInstance,submittedVertices:x.submittedVertices,submittedInstances:x.submittedInstances,ignoredTailBytes:x.ignoredTailBytes}:{})
    }))
  }))
  const extensionQueries=queries?(typeof g.extension_queries==='function'
    ?JSON.parse(g.extension_queries(JSON.stringify(queries)))
    :{unavailable:'Player predates committed extension queries'}):undefined
  return {frame,tick,digest:g.digest(),internal:report.internal,checks,passes,extensionQueries,coverage,
    timing:extensions?.timers?'delayed timestamps, ms':'unavailable'}
}
async function sweep(q,status,page){
  const {width,height,warmup,work,series,jitter}=q, tiles=[], images=[]
  try{
  for(const [index,row] of series.entries()){
    const {seed,seat}=await page.evaluate(resetSeries,{...row,code:row.state===undefined?undefined:active.code.toString("base64")})
    const commandDigest=hash(JSON.stringify([row.state,row.commands??[]]))
    for(const sample of row.samples){
      const {camera:spec,tick,label}=sample
      const lens=await page.evaluate(drawView,{spec,tick,count:warmup+1,first:true,jitter,measureDraw:q.measureDraw})
      const stamp=await page.evaluate(inspectTile,{ranges:q.ranges??[],queries:q.extensionQueries,measureDraw:q.measureDraw})
      if(q.measureDraw){
        const mask=Buffer.from(stamp.coverage.png,'base64')
        delete stamp.coverage.png
        stamp.coverage.sha256=hash(mask)
        fs.writeFileSync(path.join(work,'coverage-'+tiles.length+'.png'),mask)
      }
      if(stamp.tick!==tick)throw Error('Sampled a different tick')
      const png=await page.screenshot({type:'png',timeout:15000})
      fs.writeFileSync(path.join(work,'tile-'+tiles.length+'.png'),png)
      images.push(png.toString('base64'))
      tiles.push({series:index,seed,seat,label,commandDigest,lens,sha256:hash(png),...stamp})
    }
  }
  } finally {
    await page.evaluate(()=>{
      if(window.baseGame){g.free();window.g=baseGame;delete window.baseGame}
    })
  }
  const columns=Math.min(tiles.length,q.columns??3)
  const {sheet,thumb}=await page.evaluate(async({images,width,height,labels,columns})=>{
    const canvas=document.createElement('canvas'),rows=Math.ceil(images.length/columns)
    canvas.width=width*columns
    canvas.height=(height+32)*rows
    const ctx=canvas.getContext('2d')
    ctx.fillStyle='#101b22'
    ctx.fillRect(0,0,canvas.width,canvas.height)
    ctx.font='500 16px monospace'
    ctx.fillStyle='#d3eeeb'
    for(const [i,png] of images.entries()){
      const x=width*(i%columns),y=(height+32)*Math.floor(i/columns)
      const img=new Image()
      img.src='data:image/png;base64,'+png
      await img.decode()
      ctx.drawImage(img,x,y,width,height)
      ctx.fillText(labels[i],x+10,y+height+21,width-20)
    }
    const preview=document.createElement('canvas')
    const scale=Math.min(1,720/canvas.width,500/canvas.height)
    preview.width=Math.round(canvas.width*scale)
    preview.height=Math.round(canvas.height*scale)
    preview.getContext('2d').drawImage(canvas,0,0,preview.width,preview.height)
    return {sheet:canvas.toDataURL().split(',')[1],thumb:preview.toDataURL('image/jpeg',.8).split(',')[1]}
  },{images,width,height,columns,labels:tiles.map(t=>t.label)})
  fs.writeFileSync(path.join(work,'image.png'),sheet,'base64')
  fs.writeFileSync(path.join(work,'thumb.jpg'),thumb,'base64')
  const details=await page.evaluate(()=>{
    const report=JSON.parse(r.report())
    return {device:report.device,exposure:world.game.environment.exposure}
  })
  return {...status,tiles,columns,warmup,jitter,resolution:[width,height],...details,
    tick:tiles[0].tick,lenses:tiles.map(t=>t.lens),browser:browser.version()}
}
async function capture(q){
  const {views,width,height,tick,warmup,frames,fps,work}=q
  const status=await loadScene(q),page=active.page
  if(q.series)return sweep(q,status,page)
  const digest=await page.evaluate(pose,{tick,recording:q.recording})
  const lenses=[],images=[]
  if(frames>1)fs.mkdirSync(path.join(work,'png'))
  for(const spec of views){
    for(let i=0;i<frames;i++){
      const t=tick+Math.round(i*60/fps)
      const lens=await page.evaluate(drawView,{spec,tick:t,count:i===0?warmup+1:1,first:i===0,jitter:q.jitter})
      const image=await page.screenshot({type:'png',timeout:15000})
      if(i===0){images.push(image.toString('base64'));lenses.push(lens)}
      if(frames>1)fs.writeFileSync(path.join(work,'png',String(i).padStart(6,'0')+'.png'),image)
    }
  }
  const {sheet,thumb}=await page.evaluate(async({images,width,height})=>{
    const cols=Math.ceil(Math.sqrt(images.length)), rows=Math.ceil(images.length/cols)
    const surface=document.createElement('canvas')
    surface.width=cols*width;surface.height=rows*height
    const ctx=surface.getContext('2d')
    for(const [i,png] of images.entries()){
      const img=new Image()
      img.src='data:image/png;base64,'+png
      await img.decode()
      ctx.drawImage(img,i%cols*width,Math.floor(i/cols)*height)
    }
    const thumb=document.createElement('canvas')
    const scale=Math.min(1,768/surface.width,512/surface.height)
    thumb.width=Math.max(1,Math.round(surface.width*scale))
    thumb.height=Math.max(1,Math.round(surface.height*scale))
    thumb.getContext('2d').drawImage(surface,0,0,thumb.width,thumb.height)
    return {sheet:images.length>1?surface.toDataURL().split(',')[1]:null,thumb:thumb.toDataURL('image/jpeg',.82).split(',')[1]}
  },{images,width,height})
  fs.writeFileSync(path.join(work,'image.png'),sheet??images[0],'base64')
  fs.writeFileSync(path.join(work,'thumb.jpg'),thumb,'base64')
  const video=frames>1?await encode(work,{width,height,frames,fps:[fps,1],start:0,audio:false,samples:0}):null
  return {...status,frames,fps,tick,digest,warmup,lenses,resolution:[width,height],encoding:video}
}
async function shutdown(){
  if(closing)return
  closing=true
  clearTimeout(timer)
  closeIPC()
  await browser?.close().catch(()=>{})
  try{fs.rmdirSync(dir)}catch{}
}
let pending=Promise.resolve(),count=0
function expire(){timer=setTimeout(shutdown,180000)}
const server=net.createServer(socket=>{
  socket.on('error',()=>{})
  socket.setTimeout(250000,()=>socket.destroy())
  let input=''
  socket.setEncoding('utf8')
  socket.on('data',function read(chunk){
    input+=chunk
    if(input.length>4*1024*1024)return socket.destroy()
    if(!input.includes('\n'))return
    socket.off('data',read)
    let q
    try{q=JSON.parse(input)}catch{return socket.destroy()}
    if(q.channel!==channel||closing)return socket.destroy()
    clearTimeout(timer)
    count++
    pending=pending.then(async()=>{
      try{
        if(closing)throw Error('Preview is closing')
        const result=q.close?{closed:true}:await capture(q)
        socket.end(JSON.stringify(result)+'\n')
        if(q.close)await shutdown()
      }catch(e){socket.end(JSON.stringify({error:String(e.message).slice(0,1600)})+'\n')}
      finally{if(!--count&&!closing)expire()}
    })
  })
})
const closeIPC=await listenLocal(server,path.join(dir,'gpu'))
expire()
