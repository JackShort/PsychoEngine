import '../runtime/display-player.mjs'
// A save opens in slices in the worker, beside the page that draws and can turn back.
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {Loading} from '../../web/storage.mjs'
import {VideoSurfaceManager} from '../../web/video.mjs'

const source=name=>readFileSync(new URL('../../web/'+name,import.meta.url),'utf8')
const runtime=source('runtime.mjs')
const from=runtime.indexOf('class SaveOpening {'),to=runtime.indexOf('// End of SaveOpening.',from)
assert(from>=0&&to>from)
const SaveOpening=vm.runInNewContext(runtime.slice(from,to)+';SaveOpening')

// The worker with its queue of messages. A replay takes one tick for each millisecond.
function worker({fails}={}){
  const log=[],queue=[],replays=[]
  const opening=new SaveOpening({
    begin(request){
      if(request.damaged)throw Error('damaged_recording')
      const replay={at:0,freed:0,advance(ms){
        if(this.freed)throw Error('used after it was given back')
        this.at=Math.min(request.length,this.at+ms)
        if(this.at>=fails)throw Error('other_version')
        return this.at===request.length
      },tick(){return this.at},ticks:()=>request.length,free(){this.freed++}}
      replays.push(replay)
      return replay
    },
    finish:async({name},replay)=>{log.push([name,'open',replay.at])},
    tell:({name},tick,ticks)=>log.push([name,tick,ticks]),
    fail:({name},e)=>log.push([name,e.message]),
    later:step=>queue.push(step),
  })
  return {opening,log,queue,replays,async run(steps=Infinity){while(queue.length&&steps-->0)await queue.shift()()}}
}
const same=(a,b)=>assert.deepEqual(JSON.parse(JSON.stringify(a)),b)

test('a short save is there within the first slice and a long one comes in parts',async()=>{
  const w=worker()
  await w.opening.start({name:'a',length:50})
  same(w.log,[['a','open',50]])
  await w.opening.start({name:'b',length:120})
  same(w.log.slice(1),[['b',50,120]])
  await w.run()
  same(w.log.slice(1),[['b',50,120],['b',74,120],['b',98,120],['b','open',120]])
  assert.equal(w.opening.replay,null)
  assert.deepEqual(w.replays.map(r=>r.freed),[0,0],'the game took them')
})
test('turning back ends it after the slice that runs, and nothing is opened',async()=>{
  const w=worker()
  await w.opening.start({name:'a',length:500})
  await w.run(2)
  w.opening.leave();w.opening.leave()
  await w.run()
  same(w.log,[['a',50,500],['a',74,500],['a',98,500]])
  assert.equal(w.replays[0].freed,1)
})
test('another save takes the place of the one that opens',async()=>{
  const w=worker()
  await w.opening.start({name:'a',length:500})
  await w.opening.start({name:'b',length:60})
  await w.run()
  same(w.log,[['a',50,500],['b',50,60],['b','open',60]])
  assert.deepEqual(w.replays.map(r=>r.freed),[1,0])
})
test('a new game that comes while a save opens stays',async()=>{
  const from=runtime.indexOf("case 'reset':"),to=runtime.indexOf("case 'progress':",from)
  assert(from>=0&&to>from)
  const w=worker(),sent=[]
  let stops=0
  const take=vm.runInNewContext(`(async(data,id)=>{switch('reset'){${runtime.slice(from,to)}}})`,{
    videoSurfaces:new VideoSurfaceManager(),
    saveOpening:w.opening,message:String,send:type=>sent.push(type),navigate:async go=>go({reset:seed=>w.log.push(['new game',seed])}),
    g:{},ticks:{has_live:()=>false,stop(){stops++}},
  })
  await w.opening.start({name:'a',length:500})
  await w.run(1)
  await take({seed:7,seat:0},'menu')
  await w.run()
  same(w.log,[['a',50,500],['a',74,500],['new game',7]])
  same(sent,['reset'])
  assert.equal(stops,1,'no tick of the old game is left')
  assert.equal(w.replays[0].freed,1)
})
test('a save that does not fit says so once',async()=>{
  const w=worker({fails:70})
  await w.opening.start({name:'a',length:500,damaged:true})
  await w.opening.start({name:'b',length:500})
  await w.run()
  same(w.log,[['a','damaged_recording'],['b',50,500],['b','other_version']])
  assert.equal(w.replays[0].freed,1)
})
test('the page knows which save it waits for',()=>{
  const loads=new Loading(),item={}
  assert.equal(loads.model(),null)
  assert.equal(loads.hold('save',{id:'local'}),false,'a save goes to the worker at once')
  const one=loads.begin('load','local',item)
  assert.equal(loads.begin('load','local',item),null,'a second press')
  loads.told({request:one.request,tick:300,ticks:900})
  assert.deepEqual(loads.model(),{kind:'load',slot:'local',tick:300,ticks:900})
  assert.equal(loads.hold('save',{id:'local'}),true)
  // Another one takes its place, and what was meant for the first goes with it.
  const two=loads.begin('load','camp',{})
  loads.told({request:one.request,tick:600,ticks:900})
  assert.equal(loads.model(),null,'nothing is known of this one yet')
  assert.equal(loads.end(one.request),null)
  assert.deepEqual(two.after,[])
  loads.hold('seek',{tick:3})
  assert.deepEqual(loads.end(two.request).after,[['seek',{tick:3}]])
  assert.equal(loads.now,null)
  // The same recording can be watched after it was loaded, and a file replaces a file.
  loads.begin('load','',item,true)
  assert(loads.begin('load','',item,true)&&loads.begin('replay','',item,true))
  assert.equal(loads.leave().mode,'replay')
  assert.equal(loads.leave(),null)
})
test('a network session leaves the load to its host',async()=>{
  await import('../runtime/display-player.mjs')
  const {pe_net_query}=await import('../../target/client/player.js')
  for(const name of ['load','replay','cancelLoad','importRecording']){
    const plan=JSON.parse(pe_net_query('page',JSON.stringify({op:'command',name,data:{slot:'local'}})))
    assert.deepEqual(plan,{action:'unavailable',reason:'The host manages this action.'})
  }
})
