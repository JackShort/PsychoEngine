// Observe a real editable WebGPU game through independent CLI processes.
// Evidence has to survive after the process performing a capture has exited.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {execFile,spawn} from 'node:child_process'
import {createInterface} from 'node:readline'
import {promisify} from 'node:util'
import {gunzipSync} from 'node:zlib'
import {createHash} from 'node:crypto'
import fs from 'node:fs/promises'
import os from 'node:os'
import net from 'node:net'
import {once} from 'node:events'
import path from 'node:path'
import {fileURLToPath} from 'node:url'
import {setTimeout as delay} from 'node:timers/promises'
import {chair} from '../runtime/studio-model.mjs'
import {engineFile} from '../runtime/harness.mjs'

const root=path.resolve(fileURLToPath(new URL('../..',import.meta.url)))
const exec=promisify(execFile)
const digest=bytes=>createHash('sha256').update(bytes).digest('hex')

async function setup(t){
  const work=await fs.mkdtemp(path.join(os.tmpdir(),'pe-studio-evidence-'))
  const project=path.join(work,'game')
  const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:path.join(work,'sessions'),HEADLESS:'1'}
  delete env.ENGINE_SOCKET
  let session,counter=0
  const pe=async(op,args={},standalone=false)=>{
    const argv=session?['--session',session]:[]
    const {stdout}=await exec(engineFile(root),[...argv,op,JSON.stringify({byHand:true,...args})],{
      cwd:root,env:standalone?{...env,ENGINE_RESIDENT:'0'}:env,maxBuffer:32*1024*1024
    }).catch(error=>{
      if(error.stdout)throw Error(error.stdout.trim())
      throw error
    })
    const value=JSON.parse(stdout)
    if(value.ok===false||value.error)throw Error(stdout)
    return value
  }
  const write=(op,args={},requestKey='test-'+ ++counter)=>pe(op,{...args,requestKey})
  const build=async revision=>{
    const {id}=await write('build.create',{revision})
    const job=await pe('job.wait',{job:id,timeoutMs:180000})
    assert.equal(job.state,'succeeded',JSON.stringify(job))
    return job.result.build
  }
  const bytes=async artifact=>{
    const chunks=[]
    for(let offset=0;offset<artifact.bytes;){
      const row=await pe('artifact.read',{id:artifact.id,offset,bytes:196608})
      const chunk=Buffer.from(row.data,'base64')
      assert.ok(chunk.length)
      offset+=chunk.length
      chunks.push(chunk)
    }
    const all=Buffer.concat(chunks)
    assert.equal(all.length,artifact.bytes)
    return all
  }
  let instance
  t.after(async()=>{
    try{if(instance)await write('runtime.close',{instance})}
    finally{await fs.rm(work,{recursive:true,force:true,maxRetries:10,retryDelay:50})}
  })
  await write('project.create',{path:project,template:'blank'})
  const opened=await write('session.open',{project,branch:'main'})
  session=opened.session
  const open=async build=>{
    const game=await write('runtime.open',{build,width:640,height:360,profile:'standard',controls:true,editable:true})
    instance=game.instance
    const read=(await write('runtime.attach',{instance,access:'read'})).attachment
    const attachment=(await write('runtime.attach',{instance,access:'control'})).attachment
    const input=await write('runtime.input',{attachment,actions:[{type:'press',key:'Enter'}]})
    assert.ok(input.audit>0)
    return {instance,read,attachment}
  }
  return {project,pe,write,build,open,bytes,base:opened.revision}
}

// A mono calibration tone keeps the scheduling and resampling assertions
// independent of microphone access, installed media codecs and music assets.
function calibration(){
  const wav=Buffer.alloc(44+8000)
  wav.write('RIFF')
  wav.writeUInt32LE(wav.length-8,4)
  wav.write('WAVEfmt ',8)
  wav.writeUInt32LE(16,16)
  wav.writeUInt16LE(1,20)
  wav.writeUInt16LE(1,22)
  wav.writeUInt32LE(16000,24)
  wav.writeUInt32LE(32000,28)
  wav.writeUInt16LE(2,32)
  wav.writeUInt16LE(16,34)
  wav.write('data',36)
  wav.writeUInt32LE(8000,40)
  for(let i=0;i<4000;i++)wav.writeInt16LE(Math.round(5000*Math.sin(2*Math.PI*440*i/16000)),44+i*2)
  return wav
}

test('Studio observes the active game, keeps real performance and audio evidence, and encodes live frames',{timeout:360000},async t=>{
  const {project,pe,write,build,open,bytes,base}=await setup(t)
  await fs.mkdir(path.join(project,'assets'),{recursive:true})
  const wav=calibration()
  await fs.writeFile(path.join(project,'assets/tone.wav'),wav)
  const imported=await write('asset.import',{base,id:'tone',settings:{cue:'beep'},path:'assets/tone.wav',
    author:'engine audio test',license:'local test tone',distribute:true})
  const {revision}=await write('scene.patch',{base:imported.revision,ops:[
    {op:'game.set',field:'play',value:{state:{},sdk:{version:1},controls:{move:false},audio:{
      cues:{beep:{file:'tone',bus:'effects'}},reverb:0
    }}},
    {op:'create',id:'meter',at:[0,1,0],components:{Prop:{kind:'box',tint:'#258bc4',size:[1,1,1]}}},
  ]})
  const source=await build(revision)
  const {instance,read,attachment}=await open(source)
  const games=(await pe('runtime.list')).instances
  assert.ok(games.some(g=>g.instance===instance&&g.owner&&g.status))
  await assert.rejects(pe('runtime.poll',{attachment}),/subscribe/)
  const subscription=await write('runtime.subscribe',{attachment,entities:['meter'],profile:true,motion:true,coverage:true})
  assert.deepEqual(subscription.watching,['meter'])
  let live
  for(let i=0;i<60;i++){
    live=await pe('runtime.audio',{attachment:read})
    if(live.available)break
    await delay(150)
  }
  assert.equal(live.available,true,JSON.stringify(live))
  assert.ok(live.buses.includes('effects'))
  const observed=await pe('runtime.poll',{attachment,mode:'frames',timeoutMs:5000})
  assert.equal(observed.state,'matched')
  assert.ok(observed.rows.length>0)
  await assert.rejects(pe('runtime.poll',{attachment,mode:'unknown'}),/stream mode/)
  const profile=await pe('runtime.window',{attachment,raw:true,limit:200})
  assert.ok(profile.window)
  const ticks=profile.raw.rows.flatMap(frame=>frame.ticks??[])
  assert.ok(ticks.some(row=>row.length===8&&row[7]>row[1]))
  for(const row of ticks){
    assert.equal(row.length,8)
    for(let i=2;i<row.length;i++)assert.ok(row[i]>=row[i-1])
  }
  assert.ok(profile.metrics['cpu.tick'].max>0)
  assert.equal(profile.measured.markerErrors,0)
  // Submitting a subscription alone does not prove that its asynchronous
  // GPU readback reached this same actor, camera and broker attachment.
  let feel
  for(let i=0;i<40;i++){
    feel=await pe('runtime.feel',{attachment,entity:'meter',raw:true,limit:200})
    if(feel.coverage.tested>0)break
    await delay(100)
  }
  assert.ok(feel.coverage.tested>0,JSON.stringify({coverage:feel.coverage,why:feel.unavailable}))
  const measured=feel.frameRows.find(row=>row.visibility?.pixels>0)
  assert.ok(measured?.gpuFrame>0,JSON.stringify({coverage:feel.coverage,first:feel.frameRows[0]}))
  assert.ok(measured.visibility.tag>=2000)
  assert.equal(measured.visibility.projected.length,2)
  assert.ok(measured.visibility.surfaceMetres>0)
  assert.equal(measured.visibility.centerObject,'meter')
  assert.equal(measured.visibility.obstructed,false)
  const [x0,y0,x1,y1]=measured.visibility.bounds
  assert.ok(x1>x0&&y1>y0&&measured.visibility.pixels<=(x1-x0)*(y1-y0))
  const trace=await write('runtime.trace',{attachment})
  assert.ok(trace.artifact?.id&&!trace.gzip)
  const timeline=JSON.parse(gunzipSync(await bytes(trace.artifact)))
  assert.ok((timeline.traceEvents||timeline).length>0)

  await assert.rejects(write('runtime.audioCapture',{attachment:read,frames:256}),/control attachment/)
  await assert.rejects(write('runtime.audioCapture',{attachment,range:[7,9],frames:256}),/range or frames/)
  await assert.rejects(write('runtime.audioCapture',{attachment,buses:['effects','effects']}),/duplicate audio bus/)
  await assert.rejects(write('runtime.audition',{attachment,action:'play',events:[{cue:'beep',repeat:9}]}),/repeat/)
  const candidate={attachment,action:'preview',asset:'tone',cue:'beep',revision,sha256:digest(wav)}
  await assert.rejects(write('runtime.audition',{...candidate,sha256:'0'.repeat(64)}),/checksum mismatch/)
  const preview=await write('runtime.audition',candidate,'preview')
  assert.equal(preview.preview.sha256,candidate.sha256)
  assert.equal(preview.preview.asset,'tone')
  assert.deepEqual(await write('runtime.audition',candidate,'preview'),preview)
  const audition=await write('runtime.audition',{attachment,action:'play',cue:'beep'})
  assert.ok(audition.scheduled.length)
  const request={attachment,buses:['effects'],frames:24000,leadSamples:12000,events:[{cue:'beep',offset:1024}]}
  const mix=await write('runtime.audioCapture',request,'record')
  assert.equal(mix.available,true,JSON.stringify(mix))
  assert.equal(mix.range[1]-mix.range[0],mix.frames)
  assert.equal(mix.frames,request.frames)
  assert.ok(mix.audit>audition.audit)
  assert.ok(mix.scheduled.length===1)
  assert.ok(mix.analysis.levels.samplePeak>0)
  assert.ok(Math.abs(mix.analysis.spectrum.dominantBinHz-440)<50)
  assert.ok(!mix.pcm&&!mix.pcmFile)
  assert.deepEqual(await write('runtime.audioCapture',request,'record'),mix)
  assert.equal((await bytes(mix.floatArtifact)).length,mix.frames*8)
  const encoded=await bytes(mix.artifact)
  assert.equal(encoded.subarray(0,4).toString(),'RIFF')
  assert.equal(encoded.readUInt32LE(24),mix.sampleRate)
  assert.equal(encoded.length,44+mix.frames*4)
  const visual=await bytes(mix.visual)
  assert.equal(visual.subarray(1,4).toString(),'PNG')
  assert.deepEqual([visual.readUInt32BE(16),visual.readUInt32BE(20)],mix.analysis.axes.size)
  const restored=await write('runtime.audition',{attachment,action:'restore',preview:preview.preview.preview})
  assert.ok(restored.restored)
  assert.equal((await pe('session.attach')).revision,revision)

  await assert.rejects(write('runtime.capture',{attachment,frames:2,durationMs:100}),/choose at most one/)
  await assert.rejects(write('runtime.capture',{attachment,frames:2,buses:['effects']}),/buses requires/)
  const clip=await write('runtime.capture',{attachment,frames:4,fps:10,format:'webm',audio:true,buses:['effects']})
  assert.ok(clip.hasAudio,JSON.stringify(clip.audioUnavailable))
  assert.equal(clip.frames,4)
  assert.equal(clip.duration,0.4)
  assert.equal(clip.frameTimeline.length,4)
  assert.equal(clip.encoding.codec,clip.encoding.video)
  assert.equal(clip.encoding.decoded,4)
  assert.equal((await fs.readFile(clip.audioPath)).length,44+19200*4)
  assert.deepEqual(await fs.readFile(clip.videoPath),await bytes(clip.video))
  assert.deepEqual(await fs.readFile(clip.previews[0]),await bytes(clip.image))
  assert.equal(clip.thumbnails.length,1)
  const ended=await write('runtime.detach',{attachment},'detach')
  assert.equal(ended.detached,true)
  assert.deepEqual(await write('runtime.detach',{attachment},'detach'),ended)
  await assert.rejects(pe('runtime.query',{attachment}),/attachment/)
})

test('Studio path tracing reads the paused live camera, active build and recording, with no simulation advance',{timeout:240000},async t=>{
  const {pe,write,build,open,bytes,base}=await setup(t)
  const {revision}=await write('scene.patch',{base,ops:[
    {op:'create',id:'box',at:[0,1,0],components:{Prop:{kind:'box',tint:'#ff7100',size:[1,1,1]}}},
    {op:'create',id:'lamp',at:[2,4,3],components:{Light:{color:'#fffff0',lumens:3000,radius:14}}},
  ]})
  const id=await build(revision)
  const {instance,attachment}=await open(id)
  await delay(600)
  await write('runtime.input',{attachment,actions:[{type:'press',key:'F1'}]})
  await delay(300)
  const before=await pe('runtime.query',{attachment,parts:['camera']})
  await assert.rejects(write('runtime.capture',{attachment,pathTrace:true,frames:2}),/does not combine with pathTrace/)
  const args={attachment,pathTrace:{samples:1}}
  const trace=await write('runtime.capture',args,'trace-view')
  assert.equal(trace.instance,instance)
  assert.equal(trace.stamp.tick,before.stamp.tick)
  assert.deepEqual(trace.artifact,trace.image)
  assert.ok(trace.pathTrace?.length>0)
  assert.equal(trace.pathTrace[0].samples,1)
  const image=await bytes(trace.image)
  assert.equal(image.subarray(1,4).toString(),'PNG')
  assert.equal(image.readUInt32BE(16),trace.stamp.width)
  assert.equal(image.readUInt32BE(20),trace.stamp.height)
  const after=await pe('runtime.query',{attachment,parts:['camera']})
  assert.equal(after.stamp.tick,before.stamp.tick)
  assert.deepEqual(after.camera.eye,before.camera.eye)
  assert.deepEqual(await write('runtime.capture',args,'trace-view'),trace)
})

test('Studio models preflight real mesh bounds, gate collider reuse, replace the live model and restore it',{timeout:300000},async t=>{
  const {project,pe,write,build,open,base}=await setup(t)
  await fs.mkdir(path.join(project,'assets'),{recursive:true})
  const load=async (base,height)=>{
    await fs.writeFile(path.join(project,'assets/chair.glb'),chair(height))
    const model=await write('asset.import',{base,id:'office-chair',path:'assets/chair.glb',
      settings:{visual:true},author:'Test',license:'Original generated geometry',distribute:true})
    return model.revision
  }
  const imported=await load(base,1.1)
  const {revision}=await write('scene.patch',{base:imported,ops:[
    {op:'create',id:'seat',at:[0,.5,0],components:{
      Body:{kind:'static',shape:{type:'box',halfExtents:[.4,.55,.3]}},
    }},
    {op:'create',id:'model',parent:'seat',at:[0,-.5,0],components:{Visual:{kind:'model',asset:'office-chair'}}},
  ]})
  const raised=await load(revision,2.2)
  const fromBuild=await build(revision),next=await build(raised)
  const pair={fromBuild,build:next}
  const incompatible=await pe('models.preflight',pair)
  assert.deepEqual(incompatible.models[0].colliders,['seat'])
  assert.deepEqual(incompatible.models[0].maxExtentChange,[0,Math.fround(1.1),0])
  assert.equal(incompatible.models[0].triangles,12)
  assert.equal(incompatible.compatible,false)
  assert.deepEqual(incompatible.changed.map(x=>x.id),['office-chair'])
  assert.notEqual(incompatible.changed[0].from,incompatible.changed[0].to)
  assert.ok(incompatible.issues.some(x=>x.code==='collider_fit'))
  const plan={...pair,keepCollider:true}
  const compatible=await pe('models.preflight',plan)
  assert.equal(compatible.compatible,true,JSON.stringify(compatible.issues))
  assert.ok(compatible.warnings.some(x=>x.code==='collider_fit'))
  const {attachment,read}=await open(fromBuild)
  const query=()=>pe('runtime.query',{attachment:read,parts:['renderer','memory']})
  const before=await query()
  await assert.rejects(write('models.swap',{attachment,...pair}),/incompatible_replacement/)
  await assert.rejects(write('models.swap',{attachment:read,...plan}),/control attachment/)
  assert.equal((await query()).modelBuild,before.modelBuild)
  const request={...plan,attachment}
  const replaced=await write('models.swap',request,'model-change')
  assert.equal(replaced.previousModelBuild,fromBuild)
  assert.equal(replaced.rollback.keepCollider,true)
  assert.equal(replaced.modelBuild,next)
  assert.deepEqual(await write('models.swap',request,'model-change'),replaced)
  const after=await query()
  assert.equal(after.modelBuild,next)
  assert.deepEqual(after.memory.streaming.errors,[])
  assert.ok(after.renderer.geometry.modelGeneration>before.renderer.geometry.modelGeneration)
  const restored=await write('models.swap',{...replaced.rollback,attachment,keepCollider:true})
  assert.equal(restored.modelBuild,fromBuild)
  assert.equal((await query()).modelBuild,fromBuild)
})

// Route only this temporary game's local channel through a single-fault
// relay. All other requests, including rollback, reach the actual browser.
async function failDelivery(project,instance,fail,operation){
  const file=path.join(project,'.engine/live/games',instance+'.json')
  const record=JSON.parse(await fs.readFile(file,'utf8'))
  const address=path.join(path.dirname(record.socket),'test.sock')
  const log=[]
  const relay=net.createServer(client=>{
    client.setEncoding('utf8')
    let data=''
    client.on('error',()=>{})
    client.on('data',async function read(next){
      data+=next
      if(!data.includes('\n'))return
      client.off('data',read)
      const {op,args}=JSON.parse(data)
      log.push(op)
      try{
        if(await fail(op,args)){
          client.end(JSON.stringify({ok:false,error:'injected '+op+' failure'})+'\n')
          return
        }
      }catch(error){
        client.end(JSON.stringify({ok:false,error:String(error)})+'\n')
        return
      }
      const server=net.connect(record.socket,()=>server.write(data))
      server.on('error',()=>client.destroy())
      client.on('close',()=>server.destroy())
      server.pipe(client)
    })
  })
  relay.listen(address)
  await once(relay,'listening')
  try{
    await fs.writeFile(file,JSON.stringify({...record,socket:address}))
    await operation(log)
  }finally{
    const latest=JSON.parse(await fs.readFile(file,'utf8'))
    await fs.writeFile(file,JSON.stringify({...latest,socket:record.socket}))
    await new Promise(resolve=>relay.close(resolve))
  }
}

test('Studio rolls back earlier consumers when an update fails, then accepts a new scene and UI',{timeout:300000},async t=>{
  const {project,pe,write,build,open,base}=await setup(t)
  const ui=label=>({op:'ui.set',source:{version:1,css:'',jsx:
    'function view(u){return u.game.phase==="playing"?<screen/>:<screen><button id="begin" autofocus onPress="begin">'+label+'</button></screen>}'+
    'function handle(e){if(e.action==="begin"){command("start")}}'}})
  const original=await write('scene.patch',{base,ops:[
    ui('Play'),
    {op:'create',id:'tower',at:[0,.5,0],components:{Visual:{kind:'box',color:'#dd4400',size:[.5,1,.5]}}},
  ]})
  const edited=await write('scene.patch',{base:original.revision,ops:[
    ui('Start'),
    {op:'set',entity:'tower',component:'Transform',field:'translation',value:[1,.5,0]},
  ]})
  const fromBuild=await build(original.revision),target=await build(edited.revision)
  const pair={fromBuild,build:target}
  const plan=await pe('runtime.preflight',pair)
  assert.equal(plan.compatible,true,JSON.stringify(plan.issues))
  assert.deepEqual(plan.steps.map(x=>x.kind),['sceneSwap','uiSwap'])
  const {attachment,instance,read}=await open(fromBuild)
  await write('runtime.input',{attachment,actions:[{type:'press',key:'F1'},{type:'wait',ms:350}]})
  const current=()=>pe('runtime.selection',{attachment})
  const before=await current()
  assert.equal(before.liveBuild,fromBuild)
  await assert.rejects(write('ui.reload',{attachment:read,build:target}),/control attachment/)
  await failDelivery(project,instance,op=>op==='uiSwap',async log=>{
    const request=write('runtime.apply',{attachment,...pair},'must-recover')
    await assert.rejects(request,e=>{
      const {code,detail}=JSON.parse(e.message)
      assert.equal(code,'live_update_rolled_back')
      assert.equal(detail.failedIndex,1)
      assert.equal(detail.failedStep,'uiSwap')
      assert.match(detail.error,/injected uiSwap failure/)
      assert.equal(detail.recovered,true)
      assert.deepEqual(detail.recovery.map(row=>[row.kind,row.rolledBack]),[['sceneSwap',true]])
      assert.equal(detail.appliedBeforeFailure[0].result.sceneBuild,target)
      assert.equal(detail.recovery[0].result.sceneBuild,fromBuild)
      return true
    })
    assert.deepEqual(log,['sceneSwap','uiSwap','sceneSwap'])
  })
  const recovered=await current()
  assert.equal(recovered.liveBuild,fromBuild)
  assert.equal(recovered.liveRevision,original.revision)
  assert.equal(recovered.tick,before.tick)
  const applied=await write('runtime.apply',{attachment,...pair},'apply-scene-ui')
  assert.deepEqual(applied.applied.map(row=>row.kind),['sceneSwap','uiSwap'])
  assert.equal((await current()).liveBuild,target)
  const back=await write('runtime.apply',applied.rollback)
  assert.equal(back.build,fromBuild)
  assert.equal((await current()).liveBuild,fromBuild)
  const reloaded=await write('ui.reload',{attachment,build:target},'reload')
  assert.equal(reloaded.sourceBuild,target)
  assert.deepEqual(await write('ui.reload',{attachment,build:target},'reload'),reloaded)
  assert.equal(reloaded.tick,before.tick)
  await write('ui.reload',{attachment,build:fromBuild})
  // The scene has advanced to target. While the second request is in
  // flight, give another client a chance to publish a UI-only change on
  // that same build. Neither the stale next step nor its compensation can
  // silently undo it.
  let other
  await failDelivery(project,instance,async(op,args)=>{
    if(op==='uiSwap'&&args.continueApply){
      other=await pe('ui.reload',{attachment,build:target,requestKey:'other-writer'},true)
    }
    return false
  },async log=>{
    await assert.rejects(write('runtime.apply',{attachment,...pair},'interleaved'),e=>{
      const {code,detail}=JSON.parse(e.message)
      assert.equal(code,'live_update_rolled_back')
      assert.match(detail.error,/controls changed/)
      assert.equal(detail.recovered,false)
      assert.equal(detail.recovery[0].rolledBack,false)
      assert.match(detail.recovery[0].error,/controls changed/)
      return true
    })
    assert.deepEqual(log,['sceneSwap','uiSwap','uiSwap','sceneSwap'])
  })
  assert.equal(other.sourceBuild,target)
  const retained=await current()
  assert.equal(retained.liveBuild,target)
  assert.equal(retained.liveRevision,edited.revision)
  assert.equal(retained.tick,before.tick)
  await write('runtime.apply',applied.rollback,'back-after-interleaving')
  assert.equal((await current()).liveBuild,fromBuild)
  // A second rejection during recovery must remain visible to the caller.
  await failDelivery(project,instance,(op,args)=>op==='uiSwap'||args.sceneBuild===fromBuild,async log=>{
    await assert.rejects(write('runtime.apply',{attachment,...pair},'reject-rollback'),e=>{
      const {code,detail}=JSON.parse(e.message)
      assert.equal(code,'live_update_rolled_back')
      assert.equal(detail.recovered,false)
      assert.equal(detail.recovery[0].rolledBack,false)
      assert.match(detail.recovery[0].error,/injected sceneSwap failure/)
      return true
    })
    assert.deepEqual(log,['sceneSwap','uiSwap','sceneSwap'])
  })
  assert.equal((await current()).liveBuild,target)
})

test('F1 preserves a compiled pe.Frame world through an edit, stale request, undo and redo',{timeout:420000},async t=>{
  const {pe,write,build,open,base}=await setup(t)
  const source=delta=>[
    '@derive(std.Json)',
    'pub struct State { pub n: i64 = 0i64 }',
    'pub fn step(mut s: State, mut f: pe.Frame) {',
    '    s.n += '+delta+'i64',
    '    f.event("advanced",s.n)',
    '}',
    ''
  ].join('\n')
  const {revision:first}=await write('scene.patch',{base,ops:[
    {op:'game.set',field:'play',value:{state:{n:0},sdk:{version:1},controls:{move:false,actions:[]}}},
    {op:'script.set',id:'game',source:source(1)}
  ]})
  const a=await build(first)
  const {revision:second}=await write('scene.patch',{base:first,ops:[{op:'script.set',id:'game',source:source(7)}]})
  const b=await build(second)
  const {revision:legacy}=await write('scene.patch',{base:second,ops:[{op:'script.set',id:'game',source:[
    '@deterministic',
    'pub fn step(state: str, _input: str) -> Result<str,str> {',
    '    .Ok("{\\"state\\":${state}}")',
    '}',
    ''
  ].join('\n')}]})
  const c=await build(legacy)
  const preflight=await pe('runtime.preflight',{fromBuild:a,build:b})
  assert.equal(preflight.compatible,true,JSON.stringify(preflight))
  assert.ok(preflight.steps.some(s=>s.kind==='programSwap'),JSON.stringify(preflight))
  const cross=await pe('runtime.preflight',{fromBuild:b,build:c})
  assert.equal(cross.restartRequired,true,JSON.stringify(cross))
  assert.ok(cross.issues.some(issue=>issue.message.includes('guest')),JSON.stringify(cross.issues))
  const {attachment}=await open(a)
  const state=async()=>{
    const result=await pe('runtime.query',{attachment,parts:['gameplay']})
    return {tick:result.stamp.tick,n:result.gameplay.state.n}
  }
  const key=async ms=>write('runtime.input',{attachment,actions:[{type:'press',key:'F1'},{type:'wait',ms}]})
  const pause=async expected=>{
    await key(160)
    const view=await pe('runtime.selection',{attachment})
    assert.equal(view.paused,true)
    assert.equal(view.liveBuild,expected)
    const current=await state()
    assert.equal(current.tick,view.tick)
    return current
  }
  const run=async (prior,delta,expected)=>{
    await key(330)
    const next=await pause(expected)
    assert.ok(next.tick>prior.tick,JSON.stringify({prior,next}))
    assert.equal(next.n,prior.n+delta*(next.tick-prior.tick),JSON.stringify({prior,next,delta}))
    return next
  }
  let active
  for(let attempt=0;attempt<30;attempt++){
    await delay(150)
    active=await pe('runtime.query',{attachment,parts:['gameplay']})
    if(active.stamp.tick>0)break
  }
  assert.ok(active.stamp.tick>0,JSON.stringify(active).slice(0,1800))
  const before=await pause(a)
  assert.ok(before.tick>0,JSON.stringify(before))
  assert.equal(before.n,before.tick)
  const edit={attachment,fromBuild:a,build:b,expectedTick:before.tick}
  const applied=await write('runtime.apply',edit,'compiled-edit')
  assert.deepEqual(await write('runtime.apply',edit,'compiled-edit'),applied)
  assert.deepEqual(await state(),before)
  await assert.rejects(write('runtime.apply',edit),/changed|stale|build/i)
  await assert.rejects(write('runtime.apply',{attachment,fromBuild:b,build:c}),/incompatible_live_update/)
  assert.deepEqual(await state(),before)
  const after=await run(before,7,b)
  const back=await write('runtime.apply',{...applied.rollback,expectedTick:after.tick})
  assert.deepEqual(await state(),after)
  const undone=await run(after,1,a)
  await write('runtime.apply',{...back.rollback,expectedTick:undone.tick})
  assert.deepEqual(await state(),undone)
  await run(undone,7,b)
})


// A named service owns the project writer throughout the edit. Exercise the
// same private Studio broker channel the F1 panel uses, while independent
// clients inspect the actual renderer through HTTP, MCP and the CLI socket.
for(const transport of process.platform==='win32'?['http']:['http','socket']){
  test('Named '+transport+' service keeps editable builds, control and history in one Studio session',{timeout:240000},async t=>{
    const {project,write,build,base}=await setup(t)
    const {revision}=await write('scene.patch',{base,ops:[
      {op:'create',id:'meter',at:[0,1,0],components:{Prop:{kind:'box',tint:'#258bc4',size:[1,1,1]}}}
    ]})
    const sealed=await build(revision)
    const address=path.join(path.dirname(project),'service.sock')
    const argv=['serve',project,'--project',project,'--http','0']
    if(transport==='socket')argv.push('--socket',address)
    const env={...process.env,ENGINE_HOME:root,ENGINE_STATE:path.join(path.dirname(project),'sessions'),HEADLESS:'1'}
    delete env.ENGINE_SOCKET
    const child=spawn(engineFile(root),argv,{cwd:root,env,stdio:['ignore','pipe','pipe']})
    let fail='',session,service,instance,n=0
    child.stderr.setEncoding('utf8').on('data',data=>{fail=(fail+data).slice(-4000)})
    const ended=once(child,'exit')
    const request=async(route,data)=>{
      const response=await fetch('http://127.0.0.1:'+service.port+'/api/'+route,{method:'POST',
        headers:{Authorization:'Bearer '+service.token,'Content-Type':'application/json'},
        body:JSON.stringify(data),signal:AbortSignal.timeout(170000)})
      assert.equal(response.status,200)
      const result=await response.json()
      assert.equal(result.id,data.id)
      if(result.error)throw Error(JSON.stringify(result.error))
      if(result.result?.isError)throw Error(JSON.stringify(result.result.content))
      return result.result
    }
    const rpc=(op,args={})=>request('rpc',{api:1,id:++n,actor:'local',op,args:{...args,session}})
    const edit=(op,args={})=>rpc(op,{...args,requestKey:'service-'+ ++n})
    const mcp=async(name,args={})=>{
      const reply=await request('mcp',{jsonrpc:'2.0',id:++n,method:'tools/call',
        params:{name:'call',arguments:{name,args,session}}})
      return reply.structuredContent??JSON.parse(reply.content[0].text)
    }
    const broker=async args=>{
      const record=JSON.parse(await fs.readFile(path.join(project,'.engine/live/games',instance+'.json')))
      const socket=net.connect(record.socket)
      socket.setTimeout(120000,()=>socket.destroy(Error('broker command timed out')))
      try{
        const line=once(createInterface({input:socket}),'line')
        socket.write(JSON.stringify({token:record.channel,op:'studioAction',args})+'\n')
        const reply=JSON.parse((await line)[0])
        assert.equal(reply.ok,true,reply.error)
        assert.ok(!reply.result.error,JSON.stringify(reply.result))
        return reply.result
      }finally{socket.destroy()}
    }
    try{
      const [line]=await Promise.race([once(createInterface({input:child.stdout}),'line'),
        ended.then(([code])=>{throw Error('service stopped '+code+' '+fail)})])
      service=JSON.parse(line)
      session=(await edit('session.open',{project,branch:'main'})).session
      await assert.rejects(edit('runtime.open',{build:'invalid',editable:true,controls:true}),/"code":"invalid_request","message":"invalid build id 'invalid'"/)
      assert.deepEqual((await rpc('runtime.list')).instances,[])
      const params={build:sealed,controls:true,editable:true,width:640,height:360,requestKey:'sealed'}
      const game=await rpc('runtime.open',params)
      instance=game.instance
      assert.equal(game.build,sealed)
      assert.match(instance,/^game_/)
      assert.equal(game.status.editable,true)
      assert.equal((await mcp('runtime.open',params)).instance,instance)
      assert.equal((await mcp('runtime.list')).instances.length,1)
      if(transport==='socket'){
        const {stdout}=await exec(engineFile(root),['--socket',address,'runtime.list',JSON.stringify({session})],{cwd:root,env})
        assert.deepEqual(JSON.parse(stdout).instances.map(row=>row.instance),[instance])
      }
      const {attachment}=await mcp('runtime.attach',{instance,access:'control',requestKey:'control'})
      const read=(await edit('runtime.attach',{instance,access:'read'})).attachment
      await assert.rejects(edit('runtime.input',{attachment:read,actions:[{type:'press',key:'F1'}]}),/read-only|runtime_read_only/)
      const press=await edit('runtime.input',{attachment,actions:[{type:'press',key:'F1'}]})
      assert.ok(press.audit>0)
      const selection=await rpc('runtime.edit',{attachment,paused:true,select:['meter']})
      assert.equal(selection.paused,true)
      assert.equal((await mcp('runtime.selection',{attachment:read})).liveBuild,sealed)
      const patched=await broker({op:'patch',message:'Move meter',ops:[
        {op:'set',entity:'meter',component:'Transform',field:'translation',value:[0.5,1,0]}
      ]})
      assert.notEqual(patched.revision,revision)
      assert.equal((await rpc('session.attach')).revision,patched.revision)
      assert.equal((await mcp('runtime.selection',{attachment})).liveRevision,patched.revision)
      const before=await broker({op:'undo'})
      assert.match(before.did,/Undid: Move meter/)
      const after=await broker({op:'redo'})
      assert.match(after.did,/Did again: Move meter/)
      assert.equal((await rpc('runtime.selection',{attachment})).liveRevision,(await rpc('session.attach')).revision)
      assert.equal((await mcp('runtime.close',{instance,requestKey:'end'})).closed,true)
      instance=null
      assert.deepEqual((await rpc('runtime.list')).instances,[])
    }finally{
      if(instance)await edit('runtime.close',{instance}).catch(()=>{})
      if(child.exitCode===null&&child.signalCode===null)child.kill()
      await ended
    }
  })
}
