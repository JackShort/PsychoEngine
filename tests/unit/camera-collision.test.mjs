import {FrameClock,GpuPolicy} from '../runtime/display-player.mjs'
// Worker lifecycle contract. The integration recipe in camera_collision.mjs
// measures geometry using actual game data and WebGPU instead of these stubs.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {workerSource} from './inline-worker.mjs'

const code=await workerSource()
const request={eye:[0,2,9],target:[0,2,0],fov:48,roll:0.1}
const armed={...request,arm:{radius:0.35}}
const module=[
  "const self={},messages=[],postMessage=message=>messages.push(message)",
  code,
  "export const calls=[]",
  "export function setClock(clock,policy){frameClock=clock;GpuPolicy=policy}",
  "let missed=''",
  "export function miss(cuts,shown){missed=JSON.stringify(cuts);shownTick=shown}",
  "export function setup(lens,planar=false){",
  "  wasm={memory:{buffer:new ArrayBuffer(0)}}",
  "  manifest={renderer:planar?'planar':'spatial'}; source={game:{play:true}}",
  "  width=640;height=360;scale=1;base=new Uint8Array(4);mustRefresh=true;rebuildLevel=false",
  "  g={tick:()=>42,ended:()=>false,game_camera:()=>JSON.stringify(lens),events:()=>'[]',takeProgress(){},missed_cuts:shown=>shown<30?missed:'',timings:()=>new Float32Array(4),",
  "     hud:()=>JSON.stringify({tick:42,play:{camera:lens},receipt:{tick:42,accepted:true}})}",
  "  renderer={draw(game,opts){calls.push(JSON.parse(opts));return true},matrix:()=>new Float32Array(16),",
  "      cpu:()=>[],report:()=>JSON.stringify({lighting:{}}),timings:()=>new Float32Array(4),frame_number:()=>calls.length}",
  "  CameraController=class{",
  "      static foundationLimit(){return 8}",
  "      constructor(g,r,bytes){calls.push('init:'+bytes.length)}",
  "      free(){calls.push('free')}",
  "      solve(g,r,raw,seconds,reset){",
  "        const lens=JSON.parse(raw);if(lens.arm.invalid)throw Error('invalid request')",
  "        return JSON.stringify({reset,resolved:{eye:[0,2,4],target:lens.target,fov:lens.fov+7}})",
  "      }",
  "  }",
  "}",
  "export function replace(){base=new Uint8Array(16)}",
  "export function level(){publishLevel(null,g);rebuildLevel=false}",
  "export {changed}",
  "export async function frame(data={}){",
  "  messages.length=0",
  "  await render({deferDetail:true,width:640,height:360,scale:1,speed:0,sequence:1,...data})",
  "  return {draw:calls.at(-1),frame:messages.at(-1),state:messages.find(v=>v.type==='state')}",
  "}"
].join('\n')
async function create(name){
  const worker=await import('data:text/javascript;base64,'+Buffer.from('// '+name+'\n'+module).toString('base64'))
  const clock=new FrameClock()
  // The fixture supplies its own game, outside the Wasm handle table.
  clock.feedback=(game,_refresh,all)=>({hud:JSON.parse(game.hud()),events:[],all})
  worker.setClock(clock,GpuPolicy)
  return worker
}

test('the local effects clock follows the camera through interpolation, a tick limit and pause',async()=>{
  const worker=await create('clock')
  worker.setup(request)
  const moving=await worker.frame({speed:1,elapsed:1/120})
  assert.equal(moving.draw.alpha,.5)
  assert.equal(moving.draw.seconds,41.5/60)
  const limited=await worker.frame({speed:1,elapsed:.24,stopAtTick:42})
  assert.equal(limited.draw.alpha,1)
  assert.equal(limited.draw.seconds,42/60)
  const paused=await worker.frame()
  assert.equal(paused.draw.seconds,limited.draw.seconds)
  const menu=await worker.frame({menu:true,time:3})
  assert.equal(menu.draw.seconds,3)
})

test('the picture behind a menu says that the level stands still, and play does not',async()=>{
  const worker=await create('preview')
  worker.setup(request)
  const menu=await worker.frame({menu:true,time:1})
  const next=await worker.frame({menu:true,time:1.1,camera:{...request,jitter:true}})
  assert.equal(menu.draw.still,true)
  assert.equal(menu.draw.jitter,undefined)
  assert.equal(next.draw.still,true)
  assert.equal(next.draw.jitter,true)
  // A picture behind the curtain may lack models that would shine through later ones.
  const opening=await worker.frame({menu:true,curtain:true,time:1.2,camera:{...request,jitter:true}})
  assert.equal(opening.draw.still,undefined)
  const play=await worker.frame({speed:1,elapsed:1/120})
  assert.equal(play.draw.still,undefined)
  assert.equal(play.draw.jitter,undefined)
})

test('unarmed and menu views never construct an index',async()=>{
  const worker=await create('off')
  worker.setup(request)
  const first=await worker.frame()
  assert.deepEqual(first.draw,{...request,scale:1,alpha:1,seconds:0.7,cut:true,live:true})
  assert.ok(!('cameraArm' in first.frame))
  assert.ok(!('listener' in first.state))
  assert.deepEqual(first.state.receipts,[{tick:42,accepted:true}])
  assert.equal(first.state.receipts[0],first.state.hud.receipt)
  const menu=await worker.frame({menu:true,time:1,camera:armed})
  assert.ok(!('cameraArm' in menu.frame))
  assert.deepEqual(menu.draw.eye,armed.eye)
  assert.equal(worker.calls.length,2)
  // A cut in a tick between two pictures restarts the history of the next one, and no later one.
  const cuts=async(shown,data)=>{worker.miss({camera:true},shown);return [await worker.frame(data),await worker.frame(data)].map(f=>f.draw.cut)}
  assert.deepEqual(await cuts(29),[true,false])
  assert.deepEqual(await cuts(30),[false,false])
  assert.deepEqual(await cuts(29,{camera:request}),[false,false],'a camera of the page is not the one that was cut')
})

test('scripted lens and explicit overrides stay isolated and reset on navigation',async()=>{
  const worker=await create('enabled')
  worker.setup(armed)
  const first=await worker.frame({fovScale:1.25,reducedMotion:true,clip:[.3,140]})
  assert.deepEqual(first.frame.cameraArm.requested.clip,[.3,140])
  assert.deepEqual(first.draw.clip,[.3,140])
  assert.equal(worker.calls[0],'init:4')
  assert.equal(first.frame.cameraArm.tick,42)
  assert.equal(first.frame.cameraArm.frame,first.frame.frame)
  assert.equal(first.frame.cameraArm.reset,true)
  assert.equal(first.draw.fov,67)
  assert.equal(first.draw.roll,0)
  assert.ok(!('arm' in first.draw))
  assert.deepEqual(first.state.listener.eye,[0,2,4])
  assert.deepEqual(first.state.hud.play.camera,armed)
  assert.equal((await worker.frame()).frame.cameraArm.reset,false)
  assert.equal((await worker.frame({cut:true})).frame.cameraArm.reset,true)
  const free=await worker.frame({camera:request})
  assert.ok(!('cameraArm' in free.frame))
  assert.deepEqual(free.draw.eye,request.eye)
  assert.equal((await worker.frame()).frame.cameraArm.reset,true)
  worker.changed()
  assert.equal((await worker.frame()).frame.cameraArm.reset,true)
  worker.replace()
  assert.equal((await worker.frame()).frame.cameraArm.reset,true)
  assert.equal(worker.calls.at(-2),'init:0')
  worker.level()
  assert.equal(worker.calls.at(-1),'free')
  assert.equal((await worker.frame()).frame.cameraArm.reset,true)
  const bad=await worker.frame({camera:{...request,arm:{invalid:true}}})
  assert.equal(bad.frame.cameraArm.status,'unavailable')
  assert.deepEqual(bad.draw.eye,request.eye)
  assert.equal((await worker.frame()).frame.cameraArm.reset,true)
})

test('orthographic player reports unsupported without running the arm',async()=>{
  const worker=await create('planar')
  worker.setup(armed,true)
  const result=await worker.frame()
  assert.equal(result.frame.cameraArm.status,'unsupported')
  assert.deepEqual(result.draw.eye,request.eye)
  assert.equal(worker.calls.length,1)
})

test('development history joins only the same GPU frame and tick',async()=>{
  const {instrument}=await import('../../tools/live/page.mjs')
  const {runInNewContext}=await import('node:vm')
  const context={
    performance,addEventListener(){},document:{addEventListener(){},body:{dataset:{}}},
    requestAnimationFrame:fn=>fn(),Worker:class{addEventListener(_,fn){this.emit=data=>fn({data})}}
  }
  runInNewContext('('+instrument.toString()+')()',context)
  const worker=new context.Worker('/runtime.mjs')
  const item={tick:22,frame:7,status:'retracted'}
  for(const [i,cameraArm] of [item,{...item,frame:8},{...item,tick:23},undefined].entries()){
    worker.emit({type:'frame',tick:22,frame:7,cameraArm,breakdown:[],
      observed:{frame:i+1,gpuFrame:7,tick:22,events:[]}})
    const {stamp}=await context.__surfaceSession.snapshot(i+1)
    assert.equal(stamp.cameraArm,i===0?item:undefined)
  }
})
