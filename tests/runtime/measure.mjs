// Private harness. Load the exact player module and data from a sealed local export.
import fs from 'node:fs'
import path from 'node:path'
import crypto from 'node:crypto'
import os from 'node:os'
import { openGPU, serve, initFixture, delay, heartbeat } from './harness.mjs'
import { shots } from './shots.mjs'
import { startReport } from './start-report.mjs'
import { recordOpening } from './opening.mjs'
import { installShaderOverrides, collectShaderOverrides } from './shader-override.mjs'

const [root, output]=process.argv.slice(2)
const {operation,args,route,recording,recordingText}=JSON.parse(fs.readFileSync(0,'utf8'))
const manifest=JSON.parse(fs.readFileSync(path.join(root,'manifest.json')))
if(args.build!==manifest.build)throw Error('Build pin does not match manifest')
const folder='app-'+manifest.build
// Files that only some games have: the compiled script and the ground to walk on.
const parts={gameWasm:manifest.gameWasm,navigation:manifest.files['navigation.tiles']&&'navigation.tiles'}
// export.play asks whether a finished export starts and runs, export.opening what it reads for its first picture.
// Both take the way of a measurement, on a line without limits.
const opens=operation==='export.opening', starts=opens||operation==='export.play', release=starts||operation==='profile.measure', cost=operation==='gi.cost', forward=operation==='profile.forward'
const profile=args.profile||'standard', compact=profile==='compact'
const width=args.width??(operation==='gi.measure'?560:(release||cost||forward)&&!compact?1920:1280)
const height=args.height??(operation==='gi.measure'?324:(release||cost||forward)&&!compact?1080:720)
const report={
  verdict:'unavailable',runner:'browser',operation,profile,build:manifest.build,
  module:manifest.files['player_bg.wasm'].sha256,
  platform:[os.platform(),os.arch(),os.release(),os.cpus()[0]?.model].join(' '),
  viewport:{width,height},captures:[],errors:[],external:[],
  harness:crypto.createHash('sha256').update(fs.readFileSync(new URL(import.meta.url))).digest('hex'),
  layer:release?'static release':operation==='route.play'?'browser simulation':'instrumented camera'
}
let browser,page,server
const moved=heartbeat('load')
async function snap(label,debug=0,extra){
  const file=label+'.png'
  await page.screenshot({path:path.join(output,file),animations:'disabled',timeout:15000})
  report.captures.push({label,file,debug,...(extra||{})})
  moved('capture')
}
async function camera(){
  const {shot,debug=0}=args
  const camera=await page.evaluate(({shot,views,custom})=>{
    let settings={}
    const cameras=world.scene.entities.filter(e=>e.components.Camera)
    const existing=shot?cameras.find(e=>e.id===shot):cameras[0]
    if(existing)settings={...existing.components.Camera,eye:existing.components.Transform.translation}
    else if(shot&&Object.hasOwn(views,shot))settings=views[shot]
    else if(shot)throw Error('Unknown camera '+shot)
    return {...settings,...custom}
  },{shot,views:shots,custom:args.camera||{}})
  const tick=args.tick??camera.tick??0
  delete camera.tick
  camera.debug=debug
  camera.audit=true
  camera.seconds??=tick/60+1.2
  Object.assign(report,{camera,tick,shot:shot??null,debug})
  return camera
}
async function trial(){
  await page.exposeFunction('routeMoved',()=>moved('route'))
  const result=await page.evaluate(async({route,folder,parts})=>{
    const part=async name=>{
      if(!name)return
      const answer=await fetch(folder+'/'+name)
      if(!answer.ok)throw Error('Missing '+name)
      return new Uint8Array(await answer.arrayBuffer())
    }
    const [{default:init,Game,instantiateGameWasm},world,code,guest,walk]=await Promise.all([
        import('./'+folder+'/player.js'),fetch(folder+'/world.json').then(r=>r.text()),
        fetch(folder+'/orders.venom').then(r=>{if(!r.ok)throw Error('Missing orders.venom');return r.arrayBuffer()}),
        part(parts.gameWasm),part(parts.navigation)])
    const wasm=await init()
    const game=walk?Game.with_navigation(world,new Uint8Array(code),walk):new Game(world,new Uint8Array(code))
    if(guest)game.attachGameWasm(await instantiateGameWasm(guest))
    const config=JSON.parse(world).game
    const t0=performance.now()
    game.reset(route.seed??config.seed,route.seat??255)
    for(const item of route.commands||[])game.command(JSON.stringify(item))
    if(route.recording)game.restore(route.recordingText??JSON.stringify(route.recording))
    else for(let left=route.ticks??config.tickLimit;left>0;left-=1800){game.advance(Math.min(left,1800));await routeMoved()}
    const ms=performance.now()-t0
    const status=JSON.parse(game.status())
    const saved=game.save(),recording=JSON.parse(saved)
    const receipts=JSON.parse(game.receipts())
    const length=game.tick(),digest=game.digest()
    const checkpoints=[]
    for(const f of [.73,.31,.06]){
        const tick=Math.floor(length*f)
        game.seek(tick);const at=game.digest()
        game.seek(length)
        checkpoints.push({tick,at,match:game.digest()===digest})
    }
    game.restore(saved)
    const restored=game.digest()===digest
    game.free()
    return {status,recording,receipts,ms,checkpoints,restored,memory:wasm.memory.buffer.byteLength,
        verdict:restored&&checkpoints.every(c=>c.match)?'pass':'fail'}
  },{route,folder,parts})
  Object.assign(report,result,{route:route.id??'inline'})
}
async function capture(){
  const config=await camera()
  const result=await page.evaluate(async({config,tick,warmup})=>{
    await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
    if(tick>0)g.advance(tick)
    const start=g.digest()
    await follow(null,()=>config,restBefore(tick))
    await settlePages(first=>draw({...config,debug:0,cut:first}))
    const tiles=await settleTiles(first=>draw({...config,debug:0,cut:first}))
    const intervals=await drawStill({...config,clearGi:!!tiles},warmup)
    const frame=JSON.parse(r.report())
    return {tick:g.tick(),frameGraph:r.frame_graph?JSON.parse(r.frame_graph()):null,summary:{digest:g.digest(),unchanged:g.digest()===start,
        memoryEstimate:frame.memoryEstimate,wasm:wasm.memory.buffer.byteLength,
        lighting:frame.lighting,...(tiles&&{virtualTiles:tiles})},frame,intervals}
  },{config,tick:report.tick,warmup:Math.max(1,args.warmup??16)})
  const reached=result.tick===report.tick
  Object.assign(report,result)
  await snap('frame',config.debug)
  report.verdict=reached&&result.summary.unchanged?'pass':'fail'
  if(!reached)report.reason='The simulation ended before the requested tick'
}
try{
  server=await serve(root,{fixture:!release,cache:release,link:release&&!starts?compact?{mbps:10,rtt:80}:{mbps:20,rtt:50}:null})
  browser=await openGPU()
  report.browser=browser.version()
  const context=await browser.newContext({viewport:{width,height},deviceScaleFactor:1,serviceWorkers:'block'})
  page=await context.newPage()
  page.setDefaultTimeout(25000)
  page.on('console',m=>{if(m.type()==='error'&&report.errors.length<12)report.errors.push(m.text().slice(0,1000))})
  page.on('pageerror',e=>report.errors.push(e.message.slice(0,1000)))
  page.on('request',r=>{moved();if(!r.url().startsWith(server.url)&&!r.url().startsWith('data:')&&!r.url().startsWith('blob:'))report.external.push(new URL(r.url()).origin)})
  const hasShaderOverrides=Array.isArray(args.shaders)&&args.shaders.length>0
  if(hasShaderOverrides)await installShaderOverrides(page,args.shaders)
  if(release){
    const {profileRelease}=await import('./profile.mjs')
    const opening=opens&&recordOpening(page,manifest)
    const show=opens?label=>label==='menu'?opening.menu():null:starts?snap:undefined
    await profileRelease({page,report,url:server.url,manifest,args,transfer:server.transfer,show,own:starts,moved})
    if(hasShaderOverrides)await collectShaderOverrides(page,report)
    if(starts)Object.assign(report,startReport(report))
    if(opens)report.opening=opening.lists()
  }else{
    await page.goto(server.url)
    moved(operation)
    if(operation==='route.play')await trial()
    else{
      const info=await initFixture(page,{width,height,client:folder,content:folder,...parts,compact,scale:(cost||forward)?(args.scale??1):1,
        wholeTextures:operation==='view.capture'||operation==='view.diagnose'})
      Object.assign(report,{adapter:info.adapter,startup:info})
      if(cost){
        const {measureLighting}=await import('./gi-cost.mjs')
        await measureLighting({args,page,report,camera})
      }else if(forward){
        const {measureForward}=await import('./forward-cost.mjs')
        await measureForward({args,page,report,camera})
      }else if(operation==='view.diagnose'){
        const {diagnose}=await import('./diagnostics-view.mjs')
        await diagnose({args,recording,recordingText,page,report,snap,shots,output,folder,manifest})
      }
      else if(operation==='view.capture')await capture()
      else{
        const {measure}=await import('./diagnostics.mjs')
        await measure({operation,args,page,report,snap,camera,shots,output})
      }
    }
    if(hasShaderOverrides)await collectShaderOverrides(page,report)
  }
  if(report.external.length||report.errors.length)report.verdict='fail'
}catch(e){
  if(Array.isArray(args.shaders)&&args.shaders.length>0&&page){
    await collectShaderOverrides(page,report).catch(()=>{})
  }
  const text=String(e?.message||e).split('\n')[0].replaceAll(root,'<export>').replaceAll(process.cwd(),'<host>')
  report.verdict=/No WebGPU|browserType.launch|playwright|adapter|not installed|local test server unavailable/i.test(text)?'unavailable':'error'
  report.reason=text.slice(0,1200)
}finally{
  fs.writeFileSync(path.join(output,'report.json'),JSON.stringify(report))
  if(browser)await browser.close()
  if(server)await server.close()
}
