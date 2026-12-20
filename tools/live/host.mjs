// Local development transport. Start once per running game, independent of
// attachment lifetime. Only the engine-side broker constructs messages.
import {serve,openGPU,listenLocal} from '../../tests/harness.mjs'
import {installCoverageProbe} from './coverage.mjs'
import {feel} from './feel.mjs'
import {profileWindow} from './window.mjs'
import {instrument} from './page.mjs'
import {installLiveEdit} from './edit.mjs'
import {installStudio} from './studio.mjs'
import {installModelHooks,swapModels,swapScene,swapMaterials,swapProgram} from './swap.mjs'
import {installUI} from './ui.mjs'
import {audioHost,audioHook} from './audio.mjs'
import {execFile} from 'node:child_process'
import {promisify} from 'node:util'
import fs from 'node:fs/promises'
import path from 'node:path'
import net from 'node:net'
import {setTimeout as delay} from 'node:timers/promises'
import {createHash} from 'node:crypto'
const execFileAsync=promisify(execFile)

const config=JSON.parse(process.argv[2]?await fs.readFile(process.argv[2],'utf8'):
  await (async()=>{let s='';for await(const chunk of process.stdin)s+=chunk;return s})())
const {root,instance,build,socket}=config
// A hidden browser must expire even if a caller initially asked for a window.
if(/^(1|true|yes|on)$/i.test(process.env.HEADLESS||''))config.visible=false
const manifest=JSON.parse(await fs.readFile(path.join(root,'manifest.json')))
if(manifest.build!==build)throw Error('Wrong development build')
const server=await serve(root,{gzip:false})
const browser=await openGPU({headless:config.visible!==true})
const page=await browser.newPage({viewport:{width:config.width,height:config.height},deviceScaleFactor:1})
const errors=[]
const gameAudio=audioHost(page,config)
page.on('pageerror',e=>errors.push(e.message.slice(0,640)))
page.on('console',m=>{if(['warning','error'].includes(m.type())&&errors.length<10)errors.push(m.text().slice(0,640))})
// Set only this isolated browser's documented presentation preferences.
// The sealed application creates its own renderer and chooses all budgets.
if(config.profile)await page.addInitScript(profile=>{
  localStorage.setItem('game.renderer.profile',profile)
  localStorage.setItem('arcade.preferences.1',JSON.stringify({quality:profile}))
  localStorage.setItem('banner-preferences',JSON.stringify({profile}))
},config.profile)
await page.addInitScript(instrument)
if(config.editable){
  await page.addInitScript(installLiveEdit,{build,revision:config.revision||null})
  await page.addInitScript(installStudio)
}
await page.addInitScript(installUI)
const hooks=await fs.readFile(new URL('worker.mjs',import.meta.url),'utf8')+'\n;('+installCoverageProbe.toString()+')()\n;('+installModelHooks.toString()+')()\n'
for(const name of ['main.mjs','runtime.mjs']){
  const original=await fs.readFile(path.join(root,manifest.files[name].path))
  if(createHash('sha256').update(original).digest('hex')!==manifest.files[name].sha256)throw Error('Sealed player changed')
  const body=original.toString()+'\n'+(name==='runtime.mjs'?hooks:
    'globalThis.__observePage=()=>typeof inspect==="function"?inspect():typeof world==="object"?{phase:world.mode,tick:world.latest,hud:world.hud,audio:{enabled:world.settings.sound}}:{phase:mode,tick:hud?.tick,hud};\n')
  const instrumented=name==='main.mjs'?body+audioHook(manifest):body
  await page.route(server.url+manifest.files[name].path,r=>r.fulfill({body:instrumented,contentType:'text/javascript',headers:{
    'cache-control':'no-store','cross-origin-resource-policy':'same-origin','cross-origin-embedder-policy':'require-corp'}}))
}
await page.goto(server.url)
try{
  await page.waitForFunction(()=>globalThis.__surfaceSession?.status().observed>=2,null,{timeout:30000})
}catch(e){
  const screen=await page.locator('body').innerText().catch(()=>'')
  throw Error([e.message,screen.slice(0,400),...errors].join(' '))
}
const worker=page.workers().find(w=>w.url().endsWith('/runtime.mjs'))
if(!worker)throw Error('Rendering worker not found')
worker.on('console',m=>{if(['warning','error'].includes(m.type())&&errors.length<20)errors.push('worker: '+m.text().slice(0,640))})
const status=()=>page.evaluate(()=>({...globalThis.__surfaceSession.status(),failure:globalThis.__observePage?.()?.failure||null}))
const bounds=(v,lo,hi,base)=>Number.isFinite(v)?Math.min(hi,Math.max(lo,v)):base
const watching=new Map()
let closed=false,heartbeat=Date.now()
async function stop(){
  if(closed)return
  closed=true
  closeIPC()
  await browser.close().catch(()=>{})
  await server.close().catch(()=>{})
  await fs.rmdir(path.dirname(socket)).catch(()=>{})
  process.exit(0)
}
const subscriptions=()=>{
  const list=[...watching.values()]
  const collect=flag=>[...new Set(list.filter(x=>!flag||x[flag]).flatMap(x=>x.entities||[]))]
  return {ids:collect(),motion:collect("motion"),coverage:collect("coverage"),profile:list.some(s=>s.profile)}
}
const refresh=()=>worker.evaluate(opts=>globalThis.__watchEntities(opts),subscriptions())
async function inspect(args,capture){
  await page.evaluate(()=>globalThis.__surfaceSession.engage())
  const item=await worker.evaluate(a=>globalThis.__observeFrame(a),{...args,capture})
  const main=await page.evaluate(f=>globalThis.__surfaceSession.snapshot(f),item.stamp.frame)
  const want=new Set(args.parts||['ui','audio','input'])
  if(want.has('ui'))item.ui??=main.screen?.ui??{unavailable:'screen sample missed'}
  if(want.has('audio'))item.audio={...(main.screen?.audio||{unavailable:'No active audio context'}),
    measurement:'Scheduled Web Audio graph. Physical output level and speaker latency are unavailable.'}
  if(want.has('input'))item.input={...item.input,...main.screen?.input,arrivals:main.arrival}
  item.presentation={...main,screen:undefined,arrival:undefined}
  item.phase=main.screen?.phase
  item.viewTick=main.screen?.tick
  return item
}
async function captureClip(a){
  const frames=a.frames,fps=a.fps
  if(!Number.isInteger(frames)||frames<2||frames>300||!Number.isInteger(fps)||fps<1||fps>60)
    throw Error('Invalid live clip parameters')
  if(typeof a.work!=='string'||!a.work)throw Error('Missing live clip scratch folder')
  const stat=await fs.stat(a.work)
  if(!stat.isDirectory())throw Error('Invalid live clip scratch folder')
  const pngDir=path.join(a.work,'png')
  await fs.mkdir(pngDir,{recursive:true})
  let audioTask=null,audioPrep=null
  if(a.audio){
    audioPrep=await gameAudio('audioPrepare',{attachment:a.attachment,listener:'camera'})
    if(audioPrep?.available&&Number.isFinite(audioPrep.sampleRate)){
      const audioFrames=Math.max(1,Math.min(audioPrep.sampleRate*11,Math.round((frames/fps)*audioPrep.sampleRate)))
      audioTask=gameAudio('audioTap',{
        attachment:a.attachment,listener:'camera',buses:a.buses||['master'],
        frames:audioFrames,leadSamples:0,events:[]
      })
    }
  }
  const intervalMs=1000/fps
  const started=performance.now()
  let firstItem=null,lastItem=null
  const timeline=[]
  for(let i=0;i<frames;i++){
    const wait=started+i*intervalMs-performance.now()
    if(i>0&&wait>1)await delay(wait)
    const parts=i===0||i===frames-1?a.parts:[]
    const item=await inspect({...a,parts,hdrPoints:i===0?a.hdrPoints:undefined,gpuRanges:i===0?a.gpuRanges:undefined,extensionQueries:i===0?a.extensionQueries:undefined},true)
    const png=Buffer.from(item.png,'base64')
    delete item.png
    await fs.writeFile(path.join(pngDir,String(i).padStart(6,'0')+'.png'),png)
    timeline.push({
      index:i,tick:item.stamp?.tick??null,frame:item.stamp?.frame??null,
      gpuFrame:item.stamp?.gpuFrame??null,wallMs:Math.round((performance.now()-started)*100)/100
    })
    if(i===0)firstItem=item
    lastItem=item
  }
  const wallDurationMs=Math.max(1,performance.now()-started)
  let audioCapture=null
  if(a.audio){
    if(audioTask){
      const res=await audioTask
      if(res?.available&&typeof res.pcm==='string'){
        const raw=Buffer.from(res.pcm,'base64')
        await fs.writeFile(path.join(a.work,'audio.f32'),raw)
        const {pcm:_,...meta}=res
        audioCapture=meta
      }else{
        audioCapture={available:false,unavailable:res?.unavailable||'No committed live audio samples'}
      }
    }else{
      audioCapture={available:false,unavailable:audioPrep?.unavailable||'Live audio unavailable'}
    }
  }
  return {
    ...firstItem,
    lastStamp:lastItem.stamp,
    frames,fps,
    actualFps:Math.round((frames*1000/wallDurationMs)*100)/100,
    wallDurationMs:Math.round(wallDurationMs*100)/100,
    frameTimeline:timeline,
    ...(audioCapture?{audioCapture}:{})
  }
}
async function control(c){
  const start=await status()
  const key=String(c.key||'').slice(0,50)
  const native=async()=>worker.evaluate(q=>globalThis.__interfacePreview(q),c)
  let observation
  switch(c.type){
    case 'press':await page.keyboard.press(key);break
    case 'down':await page.keyboard.down(key);break
    case 'up':await page.keyboard.up(key);break
    case 'tab':await page.keyboard.press(c.reverse?'Shift+Tab':'Tab');break
    case 'pointerdown':await page.mouse.down({button:c.button||'left'});break
    case 'pointerup':await page.mouse.up({button:c.button||'left'});break
    case 'wheel':await page.mouse.wheel(c.x||0,c.y||c.delta||0);break
    case 'reveal':{
      const query={list:c.node,key:c.key}
      const read=()=>worker.evaluate(q=>globalThis.__interfaceItem(q),query)
      const before=await read()
      if(!before.found||!before.available)throw Error('Virtual item or its scroll owner is unavailable')
      let after=before
      if(Math.abs(before.delta)>.01){
        await page.mouse.move(...before.point)
        await page.mouse.wheel(0,before.delta)
        const until=Date.now()+2000
        do{
          await delay(25)
          after=await read()
        }while(!after.visible&&Date.now()<until)
      }
      if(!after.visible)throw Error('Ordinary wheel input could not reveal item. Check its clip, scroll owner and blockers.')
      observation={device:'wheel',before,after}
      break
    }
    case 'text':await page.keyboard.insertText(c.text);break
    case 'pointer':await page.mouse.move(c.x,c.y,{steps:Math.floor(bounds(c.steps,1,30,1))});break
    case 'click':{
      const interfaceTree=c.node&&await worker.evaluate(node=>{
        let start=0
        do{
          const tree=globalThis.__interfaceTree({start,limit:128})
          if(!tree)return null
          const row=tree.rows.find(r=>r.id===node)
          if(row)return {row,viewport:tree.viewport}
          start=tree.next
        }while(start!=null)
        return {row:null}
      },c.node)
      let point
      if(interfaceTree){
        const row=interfaceTree.row
        if(!row?.visible||row.disabled)throw Error('UI node unavailable for click')
        const b=row.clip,k=interfaceTree.viewport.scale
        if(row.hitPoint===null)throw Error('UI node has no reachable hit point')
        point=row.hitPoint?{x:k*row.hitPoint[0],y:k*row.hitPoint[1]}:{x:k*(b.x+b.width/2),y:k*(b.y+b.height/2)}
      }else point=c.node?await page.evaluate(q=>globalThis.__controlNode(q),c):c
      await page.mouse.click(point.x,point.y,{button:c.button||'left'});break
    }
    case 'activate':case 'focus':if(!await native())await page.evaluate(q=>globalThis.__controlNode(q),c);break
    case 'gamepad':if(!await native())throw Error('Controller simulation needs a portable UI');break
    case 'viewport':await page.setViewportSize({width:Math.floor(bounds(c.width,280,2560,1280)),height:Math.floor(bounds(c.height,240,1600,720))});break
    case 'wait':await delay(bounds(c.ms,0,2000,50));break
    case 'preview':case 'push':case 'pop':if(!await native())await page.evaluate(settings,c);break
    default:throw Error('Unsupported development input')
  }
  return {type:c.type,source:['activate','focus','push','pop','preview','viewport','gamepad'].includes(c.type)?'direct experiment':'browser input',observation,start,end:await status()}
}
// Temporary adapter for games using the older HTML player.
function settings({type,scale,theme,locale,labels,title,description}){
  if(type==='pop'){document.querySelector('dialog[data-inspection]:last-of-type')?.remove();return}
  if(type==='push'){
    const dialog=document.createElement('dialog')
    dialog.dataset.inspection='true'
    const heading=document.createElement('h2'),body=document.createElement('p'),close=document.createElement('button')
    heading.textContent=String(title).slice(0,150);body.textContent=String(description).slice(0,600);close.textContent='Dismiss'
    close.onclick=()=>dialog.remove()
    dialog.append(heading,body,close);document.body.append(dialog);dialog.showModal()
    return
  }
  const root=document.documentElement
  if(scale)root.style.zoom=String(Math.min(2.5,Math.max(.65,scale)))
  if(theme&&/^#[0-9a-f]{6}$/i.test(theme))root.style.setProperty('--accent',theme)
  if(locale){root.lang=locale;root.dir=/^(ar|he|fa)/.test(locale)?'rtl':'ltr'}
  for(const [key,v]of Object.entries(labels||{}).slice(0,64)){
    const el=document.getElementById(key)
    if(!el||!['BUTTON','LABEL','SPAN','P','H1','H2'].includes(el.tagName))continue
    const dest=el.querySelector('span')||el
    if(!dest.children.length)dest.textContent=String(v).slice(0,512)
  }
}
// The broker supplies an authenticated file path, never browser-selected
// contents. Read once and deliver only this package's immutable product.
async function swapPlugin(a){
  const {id,fromBuild,inputBuild,fromRevision,inputRevision,expectedTick,review}=a
  const bytes=await fs.readFile(a.world)
  if(createHash('sha256').update(bytes).digest('hex')!==a.sha256)throw Error('Plugin input seal changed')
  const {game}=JSON.parse(bytes)
  const input=(game.play??game.passive)?.pluginInputs?.[id]
  if(!input||review.change.id!==id||input.digest!==review.target||input.module!==review.module)
    throw Error('Wrong compiled input')
  return worker.evaluate(plan=>globalThis.__replacePluginInput(plan),
    {id,fromBuild,inputBuild,fromRevision,inputRevision,expectedTick,review,input})
}
const receipts=new Map()
let controls=Promise.resolve()
let liveBuild=build,liveRevision=config.revision||null,studioSeq=0
const undoStack=[],redoStack=[]
async function runPe(op,args){
  if(!config.engineBin||!config.session)throw Error('Live studio broker unavailable')
  const argv=['--actor',config.actor||'local','--session',config.session,op,JSON.stringify(args)]
  const {stdout}=await execFileAsync(config.engineBin,argv,{maxBuffer:8*1024*1024})
  const parsed=JSON.parse(stdout)
  if(parsed?.ok===false||parsed?.error)throw Error(parsed.message||parsed.error?.message||JSON.stringify(parsed))
  return parsed
}
async function readBuildManifest(root){
  const bytes=await fs.readFile(path.join(root,'manifest.json'))
  return {sha256:createHash('sha256').update(bytes).digest('hex'),json:JSON.parse(bytes)}
}
async function buildAndSwapRevision(nextRev,poseMode='preserve'){
  const key='studio-'+Date.now()+'-'+(++studioSeq)
  const job=await runPe('build.create',{revision:nextRev,requestKey:key+'-b'})
  const waited=await runPe('job.wait',{job:job.id,timeoutMs:120000})
  if(waited.state!=='succeeded')throw Error(waited.result?.error?.message||'Dev build failed')
  const nextBuild=waited.result.build
  const prevRoot=path.join(config.projectRoot,'.engine','builds',liveBuild)
  const buildRoot=path.join(config.projectRoot,'.engine','builds',nextBuild)
  const [prevM,nextM]=await Promise.all([readBuildManifest(prevRoot),readBuildManifest(buildRoot)])
  const pf=prevM.json.files||{},nf=nextM.json.files||{}
  const sceneChanged=nf['world.json']?.sha256!==pf['world.json']?.sha256
    ||nf['scenery.json']?.sha256!==pf['scenery.json']?.sha256
    ||nf['scenery/foundation.mesh']?.sha256!==pf['scenery/foundation.mesh']?.sha256
  if(sceneChanged){
    await swapScene(page,worker,server.url,{
      root:buildRoot,
      fromBuild:liveBuild,
      sceneBuild:nextBuild,
      fromRevision:liveRevision||'',
      sceneRevision:nextRev,
      manifestSha256:nextM.sha256,
      poseMode,
    })
  }
  const nextCode=nf['orders.psbc']
  if(nextCode&&nextCode.sha256!==pf['orders.psbc']?.sha256&&nf['world.json']){
    await swapProgram(worker,{
      fromBuild:liveBuild,
      programBuild:nextBuild,
      fromRevision:liveRevision||'',
      programRevision:nextRev,
      world:path.join(buildRoot,nf['world.json'].path),
      worldSha256:nf['world.json'].sha256,
      code:path.join(buildRoot,nextCode.path),
      codeSha256:nextCode.sha256,
    })
  }
  liveBuild=nextBuild
  liveRevision=nextRev
  return {ok:true,revision:nextRev,build:nextBuild}
}
if(config.editable&&config.controls){
  await page.exposeFunction('__peStudioAction',async req=>{
    try{
      if(req?.op==='describeParams'){
        return await worker.evaluate(()=>JSON.parse(typeof g?.describe_params==='function'?g.describe_params():'{}'))
      }
      if(req?.op==='paramPreview'){
        return await worker.evaluate(plan=>globalThis.__applyParams(plan),{values:req.values||{},preview:true})
      }
      if(!config.engineBin||!config.session||!config.projectRoot){
        return {error:'No engine session attached for commits'}
      }
      if(req?.op==='patch'){
        const head=(await runPe('session.attach',{})).revision
        const patched=await runPe('scene.patch',{base:head,ops:req.ops||[],requestKey:'studio-patch-'+Date.now()+'-'+(++studioSeq)})
        const applied=await buildAndSwapRevision(patched.revision,req.poseMode||'preserve')
        undoStack.push({fromRev:head,toRev:patched.revision})
        redoStack.length=0
        return applied
      }
      if(req?.op==='bakePose'){
        const ops=await worker.evaluate(()=>JSON.parse(typeof g?.settledPoseOps==='function'?g.settledPoseOps():'[]'))
        if(!ops.length)return {ok:true,count:0}
        const head=(await runPe('session.attach',{})).revision
        const patched=await runPe('scene.patch',{base:head,ops,requestKey:'studio-bake-'+Date.now()+'-'+(++studioSeq)})
        const applied=await buildAndSwapRevision(patched.revision,'bakeSettled')
        undoStack.push({fromRev:head,toRev:patched.revision})
        redoStack.length=0
        return {...applied,count:ops.length}
      }
      if(req?.op==='undo'){
        const head=(await runPe('session.attach',{})).revision
        const entry=undoStack.pop()
        const target=entry?.toRev||head
        const reverted=await runPe('revision.revert',{base:head,revision:target,requestKey:'studio-undo-'+Date.now()+'-'+(++studioSeq)})
        const applied=await buildAndSwapRevision(reverted.revision,'preserve')
        redoStack.push({revertRev:reverted.revision})
        return applied
      }
      if(req?.op==='redo'){
        const entry=redoStack.pop()
        if(!entry)return {error:'Nothing to redo'}
        const head=(await runPe('session.attach',{})).revision
        const reapplied=await runPe('revision.revert',{base:head,revision:entry.revertRev,requestKey:'studio-redo-'+Date.now()+'-'+(++studioSeq)})
        const applied=await buildAndSwapRevision(reapplied.revision,'preserve')
        undoStack.push({fromRev:head,toRev:reapplied.revision})
        return applied
      }
      return {error:'Unknown studio action'}
    }catch(e){
      return {error:String(e?.message||e)}
    }
  })
}
async function dispatch({op,args:a={},token}){
  if(token!==config.token)throw Error('Connection refused')
  heartbeat=Date.now()
  switch(op){
    case 'pluginSwap':case 'modelSwap':case 'sceneSwap':case 'materialSwap':case 'programSwap':{
      if(!config.controls||!a.requestKey)throw Error('A control attachment is required')
      if(receipts.has(a.requestKey))return receipts.get(a.requestKey)
      const runSwap=async()=>{
        let res
        if(op==='pluginSwap')res=await swapPlugin(a)
        else if(op==='modelSwap')res=await swapModels(page,worker,server.url,a)
        else if(op==='sceneSwap')res=await swapScene(page,worker,server.url,a)
        else if(op==='materialSwap')res=await swapMaterials(page,worker,server.url,a)
        else res=await swapProgram(worker,a)
        if(res?.sceneBuild){liveBuild=res.sceneBuild;liveRevision=res.sceneRevision||liveRevision}
        else if(res?.modelBuild){liveBuild=res.modelBuild;liveRevision=res.modelRevision||liveRevision}
        else if(res?.materialBuild){liveBuild=res.materialBuild;liveRevision=res.materialRevision||liveRevision}
        else if(res?.programBuild){liveBuild=res.programBuild;liveRevision=res.programRevision||liveRevision}
        return res
      }
      const task=controls.then(runSwap)
      controls=task.catch(()=>{})
      receipts.set(a.requestKey,task)
      if(receipts.size>512)receipts.delete(receipts.keys().next().value)
      return task
    }
    case 'selection':{
      const edit=await page.evaluate(()=>globalThis.__liveEdit?.state()??null)
      const st=await status()
      const base={
        editable:!!config.editable,
        liveBuild,
        liveRevision,
        paused:!!edit?.paused,
        tick:edit?.tick??st.tick??0,
        frame:edit?.frame??st.frame??0,
        gpuFrame:edit?.gpuFrame??0,
        viewMode:edit?.viewMode??'presented',
        overlays:edit?.overlays??[],
        xray:!!edit?.xray,
        isolate:!!edit?.isolate,
        camera:edit?.camera??null,
        selection:edit?.selection??[],
        hover:edit?.hover??null,
      }
      if(!base.camera){
        const q=await inspect({parts:['camera']},false)
        base.camera={eye:q.camera?.eye,target:q.camera?.target,fov:q.camera?.fov??50}
        base.tick=q.stamp?.tick??base.tick
        base.frame=q.stamp?.frame??base.frame
        base.gpuFrame=q.stamp?.gpuFrame??base.gpuFrame
      }
      if(a.capture){
        const shot=await inspect({parts:['camera']},true)
        let png=shot.png
        if(a.annotate&&base.selection.length){
          png=await page.evaluate(async({b64,selection,matrix,width,height})=>{
            const bytes=Uint8Array.from(atob(b64),c=>c.charCodeAt(0))
            const bmp=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
            const c=new OffscreenCanvas(bmp.width,bmp.height)
            const ctx=c.getContext('2d')
            ctx.drawImage(bmp,0,0)
            ctx.font='600 13px ui-monospace, SFMono-Regular, Menlo, monospace'
            for(const [idx,item] of selection.entries()){
              let px=null,py=null
              if(Array.isArray(item.worldPos)&&Array.isArray(matrix)&&matrix.length===16){
                const [x,y,z]=item.worldPos
                const m=matrix
                const cx=m[0]*x+m[4]*y+m[8]*z+m[12]
                const cy=m[1]*x+m[5]*y+m[9]*z+m[13]
                const cw=m[3]*x+m[7]*y+m[11]*z+m[15]
                if(cw>1e-5){px=(cx/cw*0.5+0.5)*c.width;py=(0.5-cy/cw*0.5)*c.height}
              }
              if(px==null&&Array.isArray(item.pixel)){
                px=item.pixel[0]*(c.width/(width||c.width))
                py=item.pixel[1]*(c.height/(height||c.height))
              }
              if(px==null)continue
              ctx.strokeStyle='#38e8ff'
              ctx.lineWidth=2
              ctx.beginPath()
              ctx.arc(px,py,11,0,Math.PI*2)
              ctx.stroke()
              const label=(idx+1)+': '+(item.entity||('#'+item.tag))+(item.material?' ['+item.material+']':'')
              const tw=ctx.measureText(label).width+10
              const lx=Math.min(c.width-tw-4,Math.max(4,px+14))
              const ly=Math.min(c.height-22,Math.max(4,py-12))
              ctx.fillStyle='rgba(10,16,26,0.86)'
              ctx.fillRect(lx,ly,tw,20)
              ctx.strokeRect(lx,ly,tw,20)
              ctx.fillStyle='#e6fbff'
              ctx.fillText(label,lx+5,ly+14)
            }
            const out=await c.convertToBlob({type:'image/png'})
            const ab=new Uint8Array(await out.arrayBuffer())
            let s=''
            for(let i=0;i<ab.length;i+=8192)s+=String.fromCharCode(...ab.subarray(i,i+8192))
            return btoa(s)
          },{b64:shot.png,selection:base.selection,matrix:shot.camera?.viewProjection||edit?.matrix,width:shot.width,height:shot.height})
        }
        base.png=png
        base.width=shot.width
        base.height=shot.height
        base.annotated=Boolean(a.annotate&&base.selection.length)
      }
      return base
    }
    case 'edit':{
      if(!config.controls||!config.editable)throw Error('Live editing requires editable and controls at launch')
      let resolvedSelect=null
      if(Array.isArray(a.select)){
        resolvedSelect=await worker.evaluate(ids=>globalThis.__resolveEntities(ids),a.select)
        if(resolvedSelect?.missing?.length){
          throw Error('Unknown entity ID(s) in select: '+resolvedSelect.missing.join(', '))
        }
      }
      const state=await page.evaluate(async({cmd,items})=>{
        const e=globalThis.__liveEdit
        if(!e)throw Error('Live edit controller unavailable')
        if(cmd.paused!==undefined)e.toggle(cmd.paused)
        if(cmd.viewMode!==undefined)e.setMode(cmd.viewMode)
        if(Array.isArray(cmd.overlays))e.setOverlays(cmd.overlays)
        if(cmd.xray!==undefined)e.setXray(cmd.xray)
        if(cmd.clearSelection)e.clearSelection()
        if(Array.isArray(items))e.setSelection(items,{append:!!cmd.append})
        if(cmd.pick)await e.pick(cmd.pick.u,cmd.pick.v,{select:!!cmd.pick.select,shift:!!cmd.pick.shift})
        if(cmd.isolate!==undefined)e.setIsolate(cmd.isolate)
        if(cmd.camera)e.setCamera(cmd.camera)
        if(cmd.frameSelection)e.frameSelection()
        return e.state()
      },{cmd:a,items:resolvedSelect?resolvedSelect.items:null})
      return {...state,liveBuild,liveRevision}
    }
    case 'status':return {...await status(),editable:!!config.editable,errors}
    case 'query':case 'capture':return inspect(a,op==='capture')
    case 'captureClip':return captureClip(a)
    case 'audio':case 'audioCapture':case 'audition':return gameAudio(op,a)
    case 'ui':{
      const tree=await worker.evaluate(q=>globalThis.__interfaceTree(q),a)
      if(tree&&a.details)tree.mirror=await page.evaluate(()=>{
        const focused=document.activeElement
        const entry=document.querySelector('#platform textarea')
        const world=document.getElementById('world')
        const backward=entry?.selectionDirection==='backward'
        const utf16=entry===focused&&entry?{
          anchor:backward?entry.selectionEnd:entry.selectionStart,
          caret:backward?entry.selectionStart:entry.selectionEnd
        }:null
        return {focus:focused?.id||focused?.tagName,active:world?.getAttribute('aria-activedescendant'),
          editing:focused===entry,entry:{label:entry?.getAttribute('aria-label'),hidden:entry?.hidden,utf16},
          rows:[...document.querySelectorAll('#semantics > [data-node]')].map(el=>({
            id:el.dataset.node,role:el.getAttribute('role'),name:el.getAttribute('aria-label')||el.textContent,
            disabled:el.disabled||false,tabIndex:el.tabIndex,aria:Object.fromEntries([...el.attributes].filter(a=>a.name.startsWith('aria-')).map(a=>[a.name.slice(5),a.value]))
          }))}
      })
      return {status:await status(),ui:tree||await page.evaluate(opts=>globalThis.__inspectUI(opts),a)}
    }
    case 'uiSwap':{
      if(!config.controls||!a.requestKey)throw Error('Control attachment required')
      if(receipts.has(a.requestKey))return receipts.get(a.requestKey)
      const bytes=await fs.readFile(a.path)
      if(bytes.length>32*1024*1024||createHash('sha256').update(bytes).digest('hex')!==a.digest)throw Error('Unsealed UI data')
      const job=worker.evaluate(data=>globalThis.__interfaceSwap(data),bytes.toString('base64'))
      receipts.set(a.requestKey,job)
      return {...await job,sourceBuild:a.sourceBuild}
    }
    case 'paramSwap':{
      if(!config.controls||!a.requestKey)throw Error('Control attachment required')
      if(receipts.has(a.requestKey))return receipts.get(a.requestKey)
      const task=controls.then(()=>worker.evaluate(plan=>globalThis.__applyParams(plan),a))
      controls=task.catch(()=>{})
      receipts.set(a.requestKey,task)
      if(receipts.size>512)receipts.delete(receipts.keys().next().value)
      return task
    }
    case 'subscribe':{
      const unique=new Set([...watching].filter(([k])=>k!==a.attachment).flatMap(([,v])=>v.entities||[]).concat(a.entities||[]))
      if(unique.size>16)throw Error('At most 16 watched entities per game')
      watching.set(a.attachment,{entities:a.entities||[],motion:!!a.motion,coverage:!!a.coverage,profile:!!a.profile})
      await refresh()
      return {watching:a.entities||[],motion:!!a.motion||!!a.coverage,coverage:!!a.coverage,profile:!!a.profile,status:await status()}
    }
    case 'detach':{
      const restored=await gameAudio(op,a)
      watching.delete(a.attachment)
      await refresh()
      return {detached:true,status:await status(),...(restored?{restored}:{})}
    }
    case 'poll':{
      const until=Date.now()+bounds(a.timeoutMs,0,10000,0)
      let result
      do{
        result=await page.evaluate(q=>globalThis.__surfaceSession.observations(q),a)
        if(result.rows.length||result.gap||Date.now()>=until||!watching.has(a.attachment))break
        await delay(25)
      }while(!closed)
      return {...result,state:!watching.has(a.attachment)?'cancelled':result.gap?'stream_gap':result.rows.length?'matched':'timed_out'}
    }
    case 'window':
    case 'trace':{
      const history=await page.evaluate(q=>globalThis.__surfaceSession.samples(q),{profile:true})
      return profileWindow(history,a,op==='trace',{instance,build})
    }
    case 'feel':{
      if(!watching.get(a.attachment)?.entities?.includes(a.entity))throw Error('Subscribe to this entity first')
      const history=await page.evaluate(q=>globalThis.__surfaceSession.samples(q),a)
      return feel(history,a)
    }
    case 'input':{
      if(!config.controls||!a.requestKey||!Array.isArray(a.actions)||!a.actions.length||a.actions.length>32)throw Error('Invalid input batch')
      if(receipts.has(a.requestKey))return receipts.get(a.requestKey)
      // Reject the whole batch before applying its first action. Slicing
      // UTF-16 at a fixed offset can split an emoji or combining sequence.
      for(const action of a.actions){
        if(action.type==='text'&&(typeof action.text!=='string'||Buffer.byteLength(action.text,'utf8')>4096))
          throw Error('Text input requires a string of at most 4 KiB in UTF-8')
      }
      const controlsTask=controls.then(async()=>{
        const receipts=[]
        for(const action of a.actions)receipts.push(await control(action))
        return {receipts}
      })
      controls=controlsTask.catch(()=>{})
      receipts.set(a.requestKey,controlsTask)
      if(receipts.size>512)receipts.delete(receipts.keys().next().value)
      return controlsTask
    }
    case 'close':setTimeout(stop,80);return {closed:true}
    default:throw Error('Unknown development operation')
  }
}
const ipc=net.createServer(client=>{
  client.setEncoding('utf8')
  client.setTimeout(20000,()=>client.destroy())
  client.on('error',()=>{})
  let request='',busy=false
  client.on('data',async data=>{
    if(busy)return
    request+=data
    if(request.length>256*1024){client.destroy();return}
    if(!request.includes('\n'))return
    busy=true
    try{
      const packet=JSON.parse(request)
      if(packet.op==='captureClip')client.setTimeout(100000,()=>client.destroy())
      const result=await dispatch(packet)
      client.end(JSON.stringify({ok:true,instance,build,result})+'\n')
    }catch(e){client.end(JSON.stringify({ok:false,error:String(e).slice(0,1350)})+'\n')}
  })
})
if(process.platform!=='win32')process.umask(0o077)
const closeIPC=await listenLocal(ipc,socket)
page.on('close',stop)
browser.on('disconnected',stop)
process.on('SIGTERM',stop)
process.on('SIGINT',stop)
setInterval(()=>{if(!config.visible&&Date.now()-heartbeat>config.idleMs)stop()},10000).unref()
