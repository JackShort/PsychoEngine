import http from 'node:http'
import fs from 'node:fs'
import path from 'node:path'
import {spawnSync} from 'node:child_process'
import {createHash,randomBytes} from 'node:crypto'
import { pathToFileURL } from 'node:url'
import { setTimeout as delay } from 'node:timers/promises'
import {pipelineBatch} from '../../web/pipelines.mjs'
export {delay}
/** Tells the engine once a second how far this process has got, as a player does. Call what it returns
 * whenever something is done, with the name of what comes next. Ends the process once the engine is gone. */
export function heartbeat(phase, intervalMs=1000){
  let steps=0
  process.stdout.on('error',()=>process.exit(1))
  setInterval(()=>process.stdout.write(JSON.stringify({steps,progress:{phase}})+'\n'),intervalMs).unref()
  return next=>{steps++;if(next)phase=next}
}
export const types={'.html':'text/html; charset=utf-8','.txt':'text/plain; charset=utf-8','.css':'text/css','.js':'text/javascript','.mjs':'text/javascript','.json':'application/json','.wasm':'application/wasm','.svg':'image/svg+xml','.woff2':'font/woff2','.png':'image/png','.ico':'image/x-icon'}
export async function serve(root, {fixture=false,gzip=true,brotli=true,cache=false,link=null}={}){
  const transfer={bytes:0,files:[],requests:0}
  // Shared bandwidth for documents, worker fetches and the Wasm download.
  let free=0
  async function deliver(res,file,name,encoding){
    const size=fs.statSync(file).size
    transfer.requests++
    if(link)await delay(link.rtt)
    const stream=fs.createReadStream(file,{highWaterMark:16384})
    for await(const chunk of stream){
      if(res.destroyed)break
      if(link){
        const now=performance.now()
        free=Math.max(free,now)+chunk.length*8/(link.mbps*1000)
        if(free-now>1)await delay(free-now)
      }
      transfer.bytes+=chunk.length
      res.write(chunk)
    }
    transfer.files.push({name,size,encoding})
    res.end()
  }
  const server=http.createServer(async(req,res)=>{
    const url=new URL(req.url,'http://localhost')
    res.setHeader('Cross-Origin-Opener-Policy','same-origin')
    res.setHeader('Cross-Origin-Embedder-Policy','require-corp')
    if(fixture&&url.pathname==='/'){
      res.setHeader('Content-Type','text/html')
      res.end('<!doctype html><html><head><meta charset="utf-8"><link rel="icon" href="data:,"><style>*{margin:0}canvas{display:block;width:100vw;height:100vh}</style></head><body><canvas></canvas></body></html>')
      return
    }
    const name=url.pathname==='/'?'/index.html':decodeURIComponent(url.pathname)
    const file=path.resolve(root,'.'+name)
    if(!file.startsWith(path.resolve(root)+path.sep)||!fs.existsSync(file)||!fs.statSync(file).isFile()){
      res.writeHead(404);res.end('No such file');return
    }
    const ext=path.extname(file)
    res.setHeader('Content-Type',types[ext]||'application/octet-stream')
    res.setHeader('Cache-Control',cache && name.startsWith('/app-')?'public, max-age=31536000, immutable':'no-store')
    const offered=(req.headers['accept-encoding']||'').split(',').map(v=>v.trim().split(';')[0])
    const br=gzip&&brotli&&offered.includes('br')&&fs.existsSync(file+'.br')
    const zip=gzip&&offered.includes('gzip')&&fs.existsSync(file+'.gz')
    const encoding=br?'br':zip?'gzip':'identity'
    if(br||zip)res.setHeader('Content-Encoding',encoding)
    res.setHeader('Vary','Accept-Encoding')
    const body=br?file+'.br':zip?file+'.gz':file
    res.setHeader('Content-Length',fs.statSync(body).size)
    if(link)await deliver(res,body,name,encoding)
    else fs.createReadStream(body).pipe(res)
  })
  await new Promise((resolve,reject)=>{
    // Forward premature bind failures to the diagnostic report. An unhandled
    // server error otherwise exits Node before the harness can save a reason.
    const failed=error=>reject(new Error('Local test server unavailable ('+(error.code||'listen')+')'))
    server.once('error',failed)
    server.listen(0,'127.0.0.1',()=>{
      server.off('error',failed)
      resolve()
    })
  })
  return {transfer,url:'http://127.0.0.1:'+server.address().port+'/',close:()=>new Promise(resolve=>{server.closeAllConnections();server.close(resolve)})}
}
// Development IPC is independent of the static site. Keep the capability
// off the transport name and use a private per-instance directory.
export async function listenLocal(server,address){
  const windows=process.platform==='win32'
  const nonce=windows?randomBytes(24).toString('hex'):null
  const endpoint=windows?'\\\\.\\pipe\\psychoengine-'+nonce:address
  await new Promise((resolve,reject)=>{
    server.once('error',reject)
    server.listen(endpoint,()=>{server.off('error',reject);resolve()})
  })
  if(windows)fs.writeFileSync(address,nonce,{flag:'wx',mode:0o600})
  return ()=>{
    server.close()
    if(windows)try{fs.unlinkSync(address)}catch{}
  }
}
// A checkout's engine. Windows cannot start the `engine` shell script.
export const engineFile=root=>path.join(root,...(process.platform==='win32'?['target','release','engine.exe']:['engine']))
export async function openGPU({headless=true,args=[],browserName='chromium'}={}){
  const entry=process.env.PSYCHOENGINE_PLAYWRIGHT||
    (process.env.NODE_LIB&&path.join(process.env.NODE_LIB,'playwright','index.mjs'))
  const libs=entry?pathToFileURL(entry).href:'playwright'
  const pw=await import(libs)
  if(/^(1|true|yes|on)$/i.test(process.env.HEADLESS||''))headless=true
  const defaultGpu=/^(1|true|yes|on)$/i.test(process.env.DEFAULT_GPU||'')
  // Chromium rounds GPU times to 100 us, which a fast card's passes stay under.
  // Chromium 147 refuses every indirect dispatch without the second flag, and with it all commands of that
  // submission ("ImmediateAddressSpace feature is not enabled"), so nothing is culled on the card.
  const always=browserName==='chromium'?['--disable-dawn-features=timestamp_quantization','--enable-unsafe-webgpu']:[]
  const flags=browserName==='chromium'&&!defaultGpu&&(process.env.CHROMIUM||process.platform==='linux')?
    [...(process.platform==='darwin'?['--use-angle=metal']:
         process.platform==='linux'?['--enable-features=Vulkan','--use-gl=angle','--use-angle=vulkan']:[]),
     '--ignore-gpu-blocklist']:[]
  // Programs that a packaged Windows app starts see its private files under %LOCALAPPDATA%. The loader of
  // Windows does not, and refuses a browser that is named by such a path.
  const chromium=process.platform==='win32'&&process.env.CHROMIUM&&fs.existsSync(process.env.CHROMIUM)?fs.realpathSync.native(process.env.CHROMIUM):process.env.CHROMIUM
  const browser=await pw[browserName].launch({headless,executablePath:browserName==='chromium'?chromium:undefined,args:[...always,...flags,...args]})
  return browser
}
export function observe(page){
  const errors=[]
  page.on('pageerror',error=>{errors.push(error.message);console.error('PAGE',error.message?.slice(0,1600))})
  page.on('console',msg=>{
    if(msg.type()==='error'){errors.push(msg.text())}
    if(errors.length<8)console.log(msg.type().toUpperCase(),msg.text().slice(0,1600))
  })
  page.on('crash',()=>{errors.push("crash");console.error('browser page crashed')})
  return errors
}
// The opening screen lies over a game until its first view is whole, and then fades. A menu is drawn and
// reported behind it by then, but takes no click and no key yet.
export async function opened(page,timeout=45000){
  await page.waitForFunction(()=>document.body.dataset.phase==='failure'||document.body.dataset.phase!=='loading'&&
    getComputedStyle(document.getElementById('startup')).visibility==='hidden',null,{timeout})
  const failed=await page.evaluate(()=>document.body.dataset.phase==='failure'&&document.body.innerText)
  if(failed)throw Error('The game did not open: '+failed.slice(0,400))
}
// Playwright base64-encodes entire route replies in one browser message.
// Keep large files on the private preview route, with a single verified
// snapshot per transfer. Drop it immediately after the last range.
export function previewFiles(read,chunkBytes=16*1024*1024){
  const pending=new Map()
  return async(route,name,contentType)=>{
    const headers=route.request().headers()
    // Imports, player WASM and the audio mixer expect complete responses.
    if(headers['x-preview-ranges']!=='1')return route.fulfill({body:read(name),contentType})
    const file=pending.get(name),start=file?.next??0
    if(headers.range!=='bytes='+start+'-')return route.abort()
    const body=file?.body??read(name)
    if(body.length<=chunkBytes)return route.fulfill({body,contentType})
    const next=Math.min(start+chunkBytes,body.length)
    if(next===body.length)pending.delete(name)
    else pending.set(name,{body,next})
    return route.fulfill({body:body.subarray(start,next),contentType,status:206,
      headers:{'Content-Range':'bytes '+start+'-'+(next-1)+'/'+body.length}})
  }
}
// The player streams virtual tiles as the camera asks for them. A picture
// taken here must do the same, or its large materials stay at the base maps.
// Both return null for a renderer without tiles, such as Compact.
export function installTiles(){
  // `whole` hands over all tiles of a page and not only the wanted ones, so a
  // moving camera finds the next ones loaded while the cache has room.
  window.tileStream=(r,prepare,read,{whole=false,served,limit=64*1024*1024}={})=>{
    const pages=new Map()
    let held=0
    const virtual=()=>{
      const status=JSON.parse(r.report()).virtualTexture
      return r.virtualRequests&&prepare&&status?.enabled&&status.feedback?status:null
    }
    // Hand over every tile the draws so far asked for. Returns the pages used.
    async function serveTiles(prefix=''){
      if(!virtual())return null
      // Feedback maps back on its own. A readback queued last lets it all land.
      await r.linearPixels(0,0,1,1)
      const wanted=r.virtualRequests(),names=[],jobs=[]
      for(let i=0;i<wanted.length;i+=5){
        const [slot,detail,x,y,mask]=wanted.subarray(i,i+5)
        const name=prefix+'materials/'+slot+'-v'+detail+'-'+x+'-'+y+'.mat'
        const keep=data=>{
          if(held+data.length>limit){pages.clear();held=0}
          pages.set(name,data)
          held+=data.length
          return data
        }
        const decode=(page,mask)=>prepare(page,mask,r.virtualFormat())
        // A whole page serves later requests as it is, so keep it decoded.
        const load=async()=>whole?pages.get(name)??keep(await decode(await read(name),0xffffffff))
          :decode(pages.get(name)??keep(await read(name)),mask)
        names.push(name)
        jobs.push(load().then(data=>{served?.();return [slot,data]}))
      }
      for(const [slot,data] of await Promise.all(jobs))r.virtualTiles(slot,data)
      return names
    }
    // Call `present` until a full rotation of the 2 x 2 feedback samples wants
    // nothing more, or to the limit. A view too large for the cache settles on
    // coarser tiles, counted by `blurredLayers`. Only beauty draws ask for
    // tiles, so `present` must not set a debug view. The caller then cuts,
    // which drops the history of these extra draws. They come in multiples of
    // `period`. Cloud dither repeats every 64 frames, so whole periods keep
    // the number a view needs from showing in the picture. `calm` is how many
    // draws in a row must want nothing.
    async function settleTiles(present,{prefix='',period=64,limit=256,calm=6}={}){
      if(!virtual())return null
      const served=new Set()
      let frames=0,quiet=0
      while(frames%period||frames<limit&&quiet<calm){
        await present(frames===0)
        frames++
        const names=await serveTiles(prefix)
        for(const name of names)served.add(name)
        const {missingTiles,staged}=virtual()
        quiet=names.length||missingTiles||staged?0:quiet+1
      }
      const {residentTiles,missingTiles,blurredLayers}=virtual()
      return {frames,pages:served.size,residentTiles,missingTiles,blurredLayers,settled:quiet>=calm}
    }
    return {serveTiles,settleTiles,streams:()=>!!virtual()}
  }
}
// The packaged interface as the player shows it in a run. It gets one frame per
// tick from the start, so transitions and captions stand where they stood in
// the game, whatever is drawn. Menu choices are not part of a recording, so
// the interface has the state it opens with.
export function installInterface(){
  window.interfaceHost=async({r,g,read,world,presentation,size,options={},profile='standard'})=>{
    const {phase='playing',settings,viewport,size:css=size}=options
    if(!r.interface_layer)throw Error('This build has no interface to capture. Build the project again.')
    const pack=await read('interface.pui').catch(()=>{throw Error('This project has no interface to capture')})
    // A project that sets none has null here.
    presentation??={}
    const {game}=world
    const audio=JSON.stringify({base:game.play?.audio,overlay:presentation.audio})
    const cameras=Object.fromEntries(world.scene.entities.filter(e=>e.components.Camera)
      .map(({id,components:c})=>[id,{eye:c.Transform.translation,...c.Camera}]))
    const prefs={sound:true,volume:.76,ambient:.78,music:.55,effects:.94,ui:.7,dialogue:1,captions:true,...settings}
    const view={locale:'',theme:'',scale:1,textScale:1,variables:{},reducedMotion:false,contrast:false,safeArea:[0,0,0,0],
      ...viewport,size:css,pixelRatio:size[0]/css[0]}
    const input=phase==='playing'?undefined:{...JSON.parse(g.bindings(JSON.stringify(presentation.controls??game.play?.controls??null),'{}')),mode:'default'}
    const model={phase,input,title:game.name,description:game.description,selected:[],teams:game.armies,cameras,view:cameras[presentation.camera],
      cursor:{mode:'visible',actual:'visible',supported:false,locked:false,pending:false,attempts:0},
      display:{profile,resolution:'fixed',scale:1,relief:null,output:{requested:'sdr',mode:'sdr'},xr:{supported:false,active:false}},
      settings:prefs,hasSave:false,otherSaves:[],persistence:{mode:'none'},touch:false}
    let at=-1,caption=''
    const frame=()=>r.interface_frame(JSON.stringify({model:{...model,caption},viewport:view,timeMs:at*1000/60,events:[]}))
    return {
      // Go to `tick`, which the game must reach, one tick at a time.
      async advance(tick,step,yields){
        if(at>tick||at<0){
          r.interface_close()
          r.interface_load(pack)
          r.interface_apart=options.mode==='layer'
          at=-1;caption=''
          await step(0)
        }
        while(at<tick){
          if(at>=0)await step(at+1)
          at++
          if(g.tick()!==at)throw Error('Simulation ended before tick '+tick)
          caption=JSON.parse(g.captureCaption(at===0?audio:''))
          frame();r.interface_layer(g,1,false)
          if(at%64===0)await yields?.(at)
        }
      },
      // The layer over the scene just drawn at this tick, as RGBA bytes.
      async pixels(alpha=1){
        frame();r.interface_layer(g,alpha,true)
        return r.interface_pixels()
      }
    }
  }
}
export async function initFixture(page,config){
  await page.evaluate(installTiles)
  await page.evaluate(installInterface)
  // A fixture page has only the renderer's files, so it gets the function's text.
  return page.evaluate(async({batchSource,compact,scale=1,width,height,fixedProducts=false,client='client',content='demo',options,previewRanges=false,wholeTextures=false,orders='orders.venom',gameWasm,navigation})=>{
    const canvas=document.querySelector('canvas')
    const adapter=await navigator.gpu?.requestAdapter({powerPreference:'high-performance'})
    if(!adapter)throw Error('No WebGPU adapter')
    canvas.width=width;canvas.height=height
    const surface=canvas.transferControlToOffscreen()
    const fetchItem=async (path,text=false)=>{
      const url=content+'/'+path
      const request=start=>fetch(url,{headers:{'X-Preview-Ranges':'1',Range:'bytes='+start+'-'}})
      let res=await (previewRanges?request(0):fetch(url))
      if(!res.ok)throw Error('Failed to load '+path)
      if(!previewRanges||res.status!==206)return text?res.text():new Uint8Array(await res.arrayBuffer())
      let bytes,offset=0
      for(;;){
        const range=/^bytes (\d+)-(\d+)\/(\d+)$/.exec(res.headers.get('Content-Range'))
        const chunk=new Uint8Array(await res.arrayBuffer())
        if(res.status!==206||!range||+range[1]!==offset||!chunk.length||
           +range[2]!==offset+chunk.length-1||+range[2]>=+range[3]||bytes&&bytes.length!==+range[3])
          throw Error('Invalid preview range for '+path)
        bytes??=new Uint8Array(+range[3])
        bytes.set(chunk,offset)
        offset+=chunk.length
        if(offset===bytes.length)return text?new TextDecoder().decode(bytes):bytes
        res=await request(offset)
      }
    }
    // The renderer takes the files of a foundation one after the other.
    const fetchFoundation=(prefix,pages)=>Promise.all(['foundation',...(pages[0]?.parts??[]).map(part=>part.name)]
      .map(name=>fetchItem(prefix+'scenery/'+name+'.mesh'))).then(async files=>new Uint8Array(await new Blob(files).arrayBuffer()))
    const start=performance.now()
    const list=fetchItem('scenery.json',true)
    const [{default:init,Game,Renderer,instantiateGameWasm,prepare_background,prepare_virtual_page},world,code,meta,base,guest,walk]=await Promise.all([
       import('./'+client+'/player.js'),fetchItem('world.json',true),fetchItem(orders),
       list,list.then(text=>fetchFoundation('',JSON.parse(text).pages)),
       // The compiled game script and the ground to walk on, which an export has as files of their own.
       gameWasm&&fetchItem(gameWasm),navigation&&fetchItem(navigation)
    ])
    const wasm=await init()
    const program=guest&&await instantiateGameWasm(guest)
    const openGame=(world,code)=>{
      const game=walk?Game.with_navigation(world,code,walk):new Game(world,code)
      if(program)game.attachGameWasm(program)
      return game
    }
    const g=openGame(world,code)
    const t1=performance.now()
    // `options` is the optional trailing JSON of Renderer.connect, such as {textures:'astc'}.
    // A capture waits for its textures, so it keeps them whole like a film. A
    // player without this method has no pool that could refuse one.
    if(wholeTextures&&Renderer.prototype.materialGoals)options={...options,wholeTextures:true}
    const r=await Renderer.connect(surface,g,meta,base,compact,width,height,scale,fixedProducts,undefined,undefined,options&&JSON.stringify(options),
      Function('return '+batchSource)()())
    if(JSON.parse(world).game.environment.sky?.asset)r.sky(await fetchItem('world.sky'))
    const loadBackground=async data=>{
      const bytes=prepare_background(data)
      let offset=0
      do{offset=r.backgroundSlice(bytes,offset)}while(offset)
    }
    if(!compact&&JSON.parse(meta).backgroundWidth)await loadBackground(await fetchItem('background.sky'))
    if(JSON.parse(meta).materials?.length){
      r.materials(await fetchItem('materials/coarse.mat'))
      const fine=await Promise.all(JSON.parse(meta).materials.map(m=>fetchItem('materials/'+m.slot+'-'+(compact?256:m.detailEdge??512)+'.mat')))
      for(const data of fine)r.materials(data)
    }
    const t2=performance.now()
    // A large scene has 20,000 pages in 20 MB of JSON, so it is parsed once.
    let names,folder,overfull
    function showPages(pages,prefix=''){
      names=new Map(pages.map(p=>[p.id,p.name]))
      folder=prefix+'scenery/'
      overfull=false
    }
    showPages(JSON.parse(meta).pages)
    async function load(id){
        const bytes=await fetchItem(folder+names.get(id)+'.mesh')
        r.page(id,bytes)
    }
    // Load all pages of the scene that is shown, or as many as the pool takes.
    async function fillPages(){
      const refused=()=>JSON.parse(r.report()).geometry.residency?.deferred??0
      const before=refused()
      let n=0
      for(const id of [...names.keys()].slice(1)){
        await load(id)
        if(++n%64===0&&refused()>before){overfull=true;return}
      }
    }
    // A scene can hold more models than the renderer has room for, and so can
    // the cells of a streamed world. Then a view asks for the ones it shows,
    // draw by draw.
    async function settlePages(draw,skip=new Set()){
      if(!overfull&&!window.world.game.play?.levels?.cells?.stream)return
      const room=()=>overfull||JSON.parse(r.report()).geometry.resident.length+skip.size<window.meta.pages.length
      // A full pool asks for nothing while its newest pages may not leave yet,
      // so only some quiet draws in a row mean that a view has all it needs.
      // Mirrors crates/desktop/src/preview_worker/session.rs.
      const [most,calm]=overfull?[2048,16]:[64,1]
      for(let n=0,quiet=0;n<most&&room();n++){
        await draw(!n)
        const ids=[...r.requests()].filter(id=>!skip.has(id))
        quiet=ids.length?0:quiet+1
        if(quiet===calm)return
        for(const id of ids)await load(id)
      }
    }
    // Cloth, hair, ribbons and droplets show where they have been, and detailed fire, splashes and
    // the sea's foam what the GPU has simulated until then. A picture takes them there from rest,
    // tick by tick, as a film does on the way to a shot. The next picture can go on from there if
    // its own way starts at the same tick and with the same camera. Mirrors
    // crates/desktop/src/preview_worker/history.rs.
    let way=null
    // As LEAD in plugins/cinema/src/lead.rs.
    const restBefore=tick=>Math.max(0,tick-480)
    const levelAt=()=>{
      const {id,entered=0}=(window.g.levelStatus&&JSON.parse(window.g.levelStatus()))||{}
      return {id,entered}
    }
    const leavePast=()=>{way=null}
    // What a draw of the game's tick needs in its options.
    const pastRun=()=>{
      if(way?.tick!==window.g.tick())return {}
      const run=[0,way.from]
      return {...way.plugins&&{filmHistory:run},...way.models&&{filmRun:run}}
    }
    // Take what has a past to the game's tick, `models` with cloth, hair and particles. The next
    // draws each go on from there if `keep`.
    async function stepPast(from,lens,plugins,models,keep){
      const g=window.g,tick=g.tick(),run=[0,from]
      const view={...lens(),scale,alpha:1,seconds:tick/60,jitter:false,cut:true,clearGi:false,audit:false,shadowAttribution:false}
      if(models)r.filmSimulationStep(g,JSON.stringify({...view,filmRun:run}),keep)
      if(plugins)r.filmHistoryStep(g,JSON.stringify({...view,filmHistory:run}),false)
      // Bound the backlog.
      if(tick%16===0){await r.linearPixels(0,0,1,1);await window.previewStep?.()}
    }
    // Go to `tick` with `advance` and take along what the last picture has come to.
    async function along(tick,camera,lens,advance){
      const g=window.g
      if(way&&way.camera===JSON.stringify(camera)&&way.tick===g.tick()&&way.tick<tick){
        const here=JSON.stringify(levelAt()),{from,plugins,models}=way
        // The draws of the last picture moved the models on from the tick before it, each anew.
        if(models)await stepPast(from,lens,false,true,g.tick()+1===tick)
        while(g.tick()+1<tick){
          const next=g.tick()+1
          await advance(next)
          // Another level brings other plugins and models.
          if(g.tick()!==next||JSON.stringify(levelAt())!==here)break
          await stepPast(from,lens,plugins,models,next+1===tick)
        }
      }
      await advance(tick)
    }
    // Bring everything with a past to the tick before the game's, from which the next draws go on.
    // Without a `start` it is that of the last picture, as for the frames of one clip. A `bare`
    // picture shows no plugins.
    async function follow(camera,lens,start,bare=false){
      const g=window.g,tick=g.tick(),before=way
      way=null
      // This player can't, so the picture says what it leaves out.
      if(!r.filmHistoryStep){
        const fluids=!bare&&!!window.world.game.pluginConfigs?.fluids,models=r.filmSimulates?.()
        if(tick>0&&(fluids||models))window.stillNotices=[{kind:'past_left_out',
          message:`The browser does not play up to the moment of a picture what runs on the graphics card, so ${[fluids&&'fire and smoke',models&&'live cloth and hair'].filter(Boolean).join(' and ')} there look as if the game had just begun.`,
          hint:fluids?'Take the picture with backend native.':'Look at it in a running player.'}]
        return
      }
      const plugins=!bare&&r.filmHistory(g),models=r.filmSimulates()
      if(!plugins&&!models)return
      const from=Math.max(start??before?.from??restBefore(tick),levelAt().entered)
      const key=JSON.stringify(camera),last=before?.from===from?before:null
      // The last tick that each is at.
      let shown=tick-1,moved=tick-1
      if(plugins)shown=r.filmHistoryOpen(0,from,tick,!(last?.plugins&&last.camera===key))
      // These don't depend on the camera, so the next view of a tick takes them over.
      if(models&&tick>from)moved=r.filmSimulationOpen(0,from,Uint32Array.of(tick-1),!last?.models)[0]
      const first=Math.min(shown,moved)+1
      if(first<tick){
        g.seek(first)
        for(let at=first;at<tick;at++){
          await stepPast(from,lens,shown<at,moved<at,at+1===tick)
          g.advance(1)
        }
      }
      way={from,camera:key,tick,plugins,models}
    }
    async function draw(cam={},count=1){
        let last=performance.now()
        const intervals=[]
        cam={...pastRun(),...cam}
        const opts=JSON.stringify({scale, ...cam,cut:false,clearGi:false})
        for(let i=0;i<count;i++){
           await new Promise(requestAnimationFrame)
           const good=r.draw(g,i>0?opts:JSON.stringify({scale,...cam}))
           if(!good)throw Error('frame not presented')
           intervals.push(performance.now()-last);last=performance.now()
        }
        return intervals
    }
    // A still after `count` frames, which start afresh. With 8 frames or more its bounce
    // light comes to rest first, and it goes on until the level of detail has too.
    async function drawStill(cam,count){
        const rest={...cam,cut:true},intervals=[]
        if(count>=8&&r.lightSettling){
           for(let i=0;i<120;i++){await draw({...rest,settle:true});rest.cut=rest.clearGi=false;if(!r.lightSettling())break}
           rest.cut=true
        }
        for(let i=0,calm=0;i<count||calm<Math.min(8,count)&&i<count+120;i++){
           intervals.push(...await draw(rest))
           calm=r.settling?.()?0:calm+1
           rest.cut=rest.clearGi=false
        }
        return intervals
    }
    const {serveTiles,settleTiles}=tileStream(r,prepare_virtual_page,fetchItem)
    Object.assign(window,{r,g,openGame,wasm,fetchItem,fetchFoundation,draw,drawStill,along,follow,restBefore,leavePast,pastRun,load,loadBackground,serveTiles,settleTiles,showPages,fillPages,settlePages,meta:JSON.parse(meta),world:JSON.parse(world)})
    return {wasm:t1-start,startup:t2-t1,memory:wasm.memory.buffer.byteLength,adapter:{vendor:adapter.info.vendor,arch:adapter.info.architecture},info:JSON.parse(r.report()).device}
  },{...config,batchSource:pipelineBatch.toString()})
}
// Where a fixture page finds the game of `tests/fixtures/<name>.venom`. Exports it once for each engine,
// player and script, for all tests.
export function authored(name){
  const scenes=path.join('target','scenes'),script=`tests/fixtures/${name}.venom`
  const key=createHash('sha256')
  for(const file of [script,script.replace(/\.venom$/,'.game.venom')])if(fs.existsSync(file))key.update(fs.readFileSync(file))
  for(const file of [engineFile(process.cwd()),'target/release/engine',...fs.readdirSync('target/client').sort().map(f=>'target/client/'+f)])
    if(fs.existsSync(file)){const {size,mtimeMs}=fs.statSync(file);key.update(`${file} ${size} ${mtimeMs}\n`)}
  const start=`${name}-${key.digest('hex').slice(0,16)}-`
  fs.mkdirSync(scenes,{recursive:true})
  const made=fs.readdirSync(scenes).find(dir=>dir.startsWith(start)&&fs.existsSync(path.join(scenes,dir,'author.json')))
  const out=made?path.join(scenes,made):fs.mkdtempSync(path.join(scenes,start))
  if(!made){
    const done=spawnSync(process.env.PYTHON||'python3',['-B','scripts/author.py',script,'--out',out],{encoding:'utf8'})
    if(done.status!==0)throw Error(`${name} was not exported: ${done.error??done.stdout+done.stderr}`)
  }
  const {build,project}=JSON.parse(fs.readFileSync(path.join(out,'author.json'),'utf8'))
  const root=path.join(project,'dist/web','app-'+build)
  const {gameWasm,files}=JSON.parse(fs.readFileSync(path.join(root,'manifest.json'),'utf8'))
  return {root,client:'.',content:'.',gameWasm,navigation:files['navigation.tiles']&&'navigation.tiles'}
}
export async function fixture(callback,{width=1200,height=760,compact=false,scale=1,fixedProducts=false,root='target',content='demo',client='client',options,gameWasm,navigation}={}){
 const server=await serve(root,{fixture:true})
 const browser=await openGPU()
 try{
   const page=await browser.newPage({viewport:{width,height}})
   const errors=observe(page)
   await page.goto(server.url)
   console.log('browser',browser.version(),{width,height,compact,scale})
   const info=await initFixture(page,{compact,width,height,scale,fixedProducts,client,content,options,gameWasm,navigation})
   console.log('renderer',info)
   await callback(page,errors)
   if(errors.length)throw Error(errors.join('\n').slice(0,2048))
 }finally{
   await browser.close()
   await server.close()
 }
}
