import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {GpuPolicy,InputRules} from '../runtime/display-player.mjs'
import {playerBindings} from '../../web/input.mjs'
import {startupTransfer} from '../runtime/profile.mjs'

const entry={path:'index.html',bytes:60,transfer:30}
const data={path:'app-xyz/data',bytes:1024,transfer:500,brotli:{bytes:300,direct:1},startup:true}
const camera={path:'app-xyz/camera',bytes:80,transfer:35,brotli:{bytes:18},startup:true}
const music={path:'app-xyz/music',bytes:999,transfer:960,startup:false}
const m={build:'xyz',entry,files:{data,camera,music}}
const file=(path,size,encoding='identity')=>({name:'/'+path,size,encoding})
const start=[file(entry.path,30,'gzip'),file('app-xyz/manifest.json',56,'gzip')]

// Exercise the stock portable host's handshake without a device. The worker
// tests in material-slices cover the actual upload and residency accounting.
const host=readFileSync(new URL('../../web/platform.mjs',import.meta.url),'utf8')
function player(config,initial={ready:0,total:2}){
  const ctx={
    playerBindings,rules:new InputRules(),presentation:{startup:config},game:{},ready:false,playable:false,phase:'menu',hud:{},
    events:[],feedback:{},loads:{now:null},startup:{hidden:false},document:{body:{dataset:{phase:'loading'}}},
    commands:[],command:c=>ctx.commands.push(c),now:()=>ctx.time,firstMenuAt:undefined,replayUntil:0,
    audio:null,mark(){},arrived(){},cursor:{point(){}},cursorSync(){},accessibility(){},settleStereo(){},surface:{focus(){}},shown:{show(){}},
    sample(){},presented:[],timings:[],busyCallbacks:0,stereo:null,resolution:{present(){}},cadence:{refresh:8.33}
  }
  const block=(a,b)=>host.slice(host.indexOf(a),host.indexOf(b,host.indexOf(a)))
  const api=vm.runInNewContext([
    block('function materialGate(','function mark('),block('function route(','function change('),
    block('function intent(','function command('),block('function feedbackReceived(','// Counts are callback'),';({receive,route})'
  ].join('\n'),ctx)
  api.receive({data:{type:'ready',earlyMaterials:initial}})
  const frame=(time,earlyMaterials,commands=[],view)=>{
    ctx.time=time
    ctx.frame={phase:ctx.phase,sequence:1,tick:0,events:[]}
    api.receive({data:{type:'frame',sequence:1,tick:0,breakdown:[],earlyMaterials,interface:{commands},...(view&&{view})}})
    return ctx.document.body.dataset.phase
  }
  return {ctx,frame,route:api.route}
}

test('early materials hold input and menu readiness through the last loading frame',()=>{
  const {ctx,frame,route}=player({waitForEarlyMaterials:true})
  assert.equal(ctx.phase,'loading')
  route({type:'key',key:'Enter'})
  assert.equal(frame(5000,{ready:1,total:2},[{kind:'platform',name:'start'}]),'loading')
  assert.equal(ctx.startup.hidden,true)
  assert.equal(ctx.commands.length,0)
  assert.equal(frame(5120,{ready:2,total:2}),'loading')
  assert.deepEqual({...ctx.startupGate.status},{ready:2,total:2,elapsedMs:120,timedOut:false})
  // The maps that a project marks come first and the rest of the view next.
  assert.equal(frame(5130,undefined,[],{pages:2,maps:1,light:true}),'loading')
  assert.equal(frame(5140),'loading')
  route({type:'key',key:'Enter'})
  assert.equal(ctx.events.length,0)
  assert.equal(frame(5150),'menu')
  route({type:'key',key:'Enter'})
  assert.equal(ctx.events.length,1)
})

test('early loading is optional, has no minimum duration and falls back on failure or timeout',()=>{
  assert.equal(player().frame(0),'menu')
  const config={waitForEarlyMaterials:true}
  assert.equal(player(config,{ready:0,total:0}).frame(0),'menu')
  assert.equal(player(config,{ready:2,total:2}).frame(0),'menu')
  const lost=player(config)
  lost.frame(0,{ready:1,total:2,failed:1})
  lost.frame(16)
  assert.equal(lost.frame(32),'menu')
  assert.equal(lost.ctx.startupGate.status.timedOut,false)
  for(const [timeoutMs,limit] of [[undefined,12000],[5,100],[1300,1300],[90000,60000]]){
    const {ctx,frame}=player({...config,timeoutMs})
    const partial={ready:1,total:2}
    frame(4000,partial)
    frame(3999+limit,partial)
    assert.equal(ctx.phase,'loading')
    frame(4000+limit,partial)
    assert.equal(ctx.startupGate.status.timedOut,true)
    frame(4016+limit)
    assert.equal(frame(4032+limit),'menu')
  }
})

test('the first view stays covered until it is whole or the time is up',()=>{
  const lacks={pages:-1,maps:0,light:true}
  const {ctx,frame,route}=player()
  assert.equal(frame(2000,undefined,[],lacks),'loading')
  for(const view of [{pages:3,maps:0,light:false},{pages:0,maps:2,light:false},{pages:0,maps:0,light:true}]){
    assert.equal(frame(2500,undefined,[],view),'loading')
    route({type:'key',key:'Enter'})
  }
  assert.equal(ctx.startup.hidden,false)
  assert.equal(ctx.events.length,0)
  assert.equal(frame(2600,undefined,[],{pages:0,maps:0,light:false}),'menu')
  assert.equal(ctx.startup.hidden,true)
  assert.deepEqual({...ctx.firstView.status},{pages:0,maps:0,light:false,elapsedMs:600,timedOut:false})
  route({type:'key',key:'Enter'})
  assert.equal(ctx.events.length,1)
  for(const [viewTimeoutMs,limit] of [[undefined,3000],[700,700],[90000,60000]]){
    const slow=player({viewTimeoutMs})
    slow.frame(1000,undefined,[],lacks)
    assert.equal(slow.frame(999+limit,undefined,[],lacks),'loading')
    assert.equal(slow.frame(1000+limit,undefined,[],lacks),'menu')
    assert.equal(slow.ctx.firstView.status.timedOut,true)
  }
  const off=player({viewTimeoutMs:0})
  assert.equal(off.frame(0,undefined,[],lacks),'menu')
  assert.equal(off.ctx.firstView,undefined)
})

test('sidecars count only on the routes where the server sent them',()=>{
  const inputs=[...start,file(data.path+'.br',300)]
  const q=startupTransfer(m,inputs,386)
  assert.equal(q.encoding,'gzip+sidecars')
  assert.equal(q.received,386)
  assert.equal(q.estimated,35)
  assert.equal(q.wire,421)
  assert.deepEqual(q.direct,['/app-xyz/data.br'])
  assert.deepEqual(q.estimates,[{name:'/app-xyz/camera',bytes:35,encoding:'gzip'}])
  assert.equal(startupTransfer(m,[...inputs,file(camera.path,18,'br')],404).wire,404)
})
test('mixed host and canonical fallbacks pay the cost of each file',()=>{
  const rows=[...start,file(data.path,500,'gzip'),file(camera.path,18,'br'),file(music.path,960,'gzip')]
  const q=startupTransfer(m,rows,604)
  assert.equal(q.encoding,'br+gzip')
  assert.equal(q.wire,604)
  assert.equal(q.estimates.length,0)
  assert.equal(startupTransfer(m,rows,614).wire,614)
})
test('identity hosts pay for uncompressed assets and retries',()=>{
  const a=[file(entry.path,60),file('app-xyz/manifest.json',119),file(data.path+'.br',300)]
  const q=startupTransfer(m,a,479)
  assert.equal(q.wire,559)
  assert.equal(q.encoding,'identity+sidecars')
  const retry=startupTransfer(m,[...a,file(data.path,1024)],1503)
  assert.equal(retry.wire,1583)
  assert.equal(retry.repeats,1024)
})
test('missing cold observation is unavailable',()=>{
  for(const records of [[],[start[0]],[start[1]]]){
    assert.equal(startupTransfer(m,records,0).wire,null)
  }
  assert.equal(startupTransfer(m,start,null).wire,null)
  assert.throws(()=>startupTransfer(m,[...start,file(camera.path,-1)],86))
})

test('an outstanding display opportunity is consumed at most once after a frame',()=>{
  const {ctx,frame}=player()
  const steps=[]
  ctx.step=(...args)=>{steps.push(args);ctx.busyCallbacks=0}
  ctx.busyCallbacks=4
  frame(7)
  assert.equal(steps.length,0)
  ctx.phase='playing'
  frame(23)
  frame(27)
  assert.deepEqual(steps,[[23,null,true]])
  ctx.busyCallbacks=1
  ctx.stereo={}
  frame(36)
  assert.equal(steps.length,1)
})


test('GPU startup policy releases failed maps and stops polling at completion',()=>{
  assert.equal(GpuPolicy.materials(false,0,3,0,0,NaN),-2)
  assert.equal(GpuPolicy.materials(true,0,3,0,0,NaN),33)
  assert.equal(GpuPolicy.materials(true,1,3,1,11999,NaN),33)
  assert.equal(GpuPolicy.materials(true,1,3,1,12000,NaN),-1)
  assert.equal(GpuPolicy.materials(true,2,3,1,12000,NaN),0)
  assert.equal(GpuPolicy.materials(true,0,3,0,100,1),-1)
  assert.equal(GpuPolicy.materials(true,0,3,0,60000,90000),-1)
})
