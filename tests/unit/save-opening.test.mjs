import '../runtime/display-player.mjs'
// A save opens in slices in the worker, beside the page that draws and can turn back.
import test from 'node:test'
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import vm from 'node:vm'
import {Loading} from '../../web/storage.mjs'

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
  const take=vm.runInNewContext(`(async(data,id)=>{switch('reset'){${runtime.slice(from,to)}}})`,{
    saveOpening:w.opening,message:String,send:type=>sent.push(type),navigate:async go=>go({reset:seed=>w.log.push(['new game',seed])}),
  })
  await w.opening.start({name:'a',length:500})
  await w.run(1)
  await take({seed:7,seat:0},'menu')
  await w.run()
  same(w.log,[['a',50,500],['a',74,500],['new game',7]])
  same(sent,['reset'])
  assert.equal(w.replays[0].freed,1)
})
test('the arcade page tells the worker when it no longer waits for a save',()=>{
  const arcade=source('arcade.mjs'),cut=(a,b)=>arcade.slice(arcade.indexOf(a),arcade.indexOf(b,arcade.indexOf(a)))
  const page=(operation,mode)=>{
    const posted=[],ctx={mode,run:0,sequence:0,game:{seed:3},operation,replay:null,time:1000,now:()=>ctx.time,
      post:type=>posted.push(type),phase(next){ctx.mode=next},progress:{start(){}}}
    const known=new Set(Object.keys(ctx))
    // Whatever else these functions touch on the page does nothing here.
    const nothing=new Proxy(function(){},{get:(_,k)=>k===Symbol.toPrimitive?()=>'':nothing,apply:()=>nothing,set:()=>true})
    const scope=new Proxy(ctx,{has:(_,k)=>typeof k==='string',get:(_,k)=>k===Symbol.unscopables?undefined:known.has(k)||k in ctx?ctx[k]:k in globalThis?globalThis[k]:nothing})
    const api=Function('scope',`with(scope){${cut('function menu(){','function gesture(').replace(/function menuShot[\s\S]*/,'')}
${cut('let shown=0','function comeBack(')};var comeBack=()=>{};return {menu,turnBack,show(){shown=now()}}}`)(scope)
    return {posted,ctx,...api}
  }
  const save={id:'open-1',item:{record:''},previous:'menu'}
  const lost=page(save,'starting');lost.menu()
  assert.deepEqual([lost.posted,lost.ctx.operation],[['leaveSave'],null])
  const fresh=page({id:'open-1'},'starting');fresh.menu()
  assert.deepEqual(fresh.posted,[],'a new game that starts is no save')
  // A press right after the button came up is a second one on Continue. Escape comes without an event.
  const press=page(save,'starting');press.show()
  press.ctx.time+=100;press.turnBack({})
  assert.deepEqual(press.posted,[])
  press.ctx.time+=300;press.turnBack({})
  assert.deepEqual(press.posted,['leaveSave'])
  const escape=page(save,'starting');escape.show();escape.turnBack()
  assert.deepEqual(escape.posted,['leaveSave'])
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
test('a network session leaves the load to its host',()=>{
  const session=source('network/session.mjs')
  const start=session.indexOf('function command(name,data){'),end=session.indexOf('\nfunction predict(',start)
  assert(start>=0&&end>start)
  const said=[],never=new Proxy({},{get(){throw Error('it did something')}})
  const command=vm.runInNewContext(session.slice(start,end)+';command',{effects:{caption:v=>said.push(v)},dialog:never,peer:never,settings:never})
  for(const name of ['load','replay','cancelLoad','importRecording'])command(name,{slot:'local'})
  assert.deepEqual(said,Array(4).fill('The host manages this action.'))
})
