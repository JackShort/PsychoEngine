import assert from 'node:assert/strict'
import test from 'node:test'
import { bindings } from '../runtime/display-player.mjs'
import { LevelStream } from '../../web/levels.mjs'

const {Game,Renderer}=bindings
const index={version:1,initial:'a',scenes:{a:'',b:'levels/'+'b'.repeat(20)+'/'}}
const project={
  game:{schema:1,id:'switch',name:'Navigation',scene:'main',seed:7,
    tickLimit:600,rules:'game',environment:{},terrain:{},play:{
      levels:{version:1,initial:'a',shared:['common'],
        scenes:{a:{},b:{tags:['other'],camera:'b_cam'}}}}},
  scene:{schema:1,scene:'main',entities:['a_cam','b_cam','common'].map(id=>({
    id,name:id,tags:id==='b_cam'?['other']:[],
    components:id==='common'?{}:{Transform:{translation:[0,3,8]},Camera:{target:[0,0,0],fov:50}}
  }))},scripts:{game:''},assets:{}
}
const opening=(state={})=>{
  const calls=[]
  let resume
  const blocked=new Promise(resolve=>resume=resolve)
  const driver={
    headerPtr:()=>23,
    supportsAsyncPipelines:()=>true,
    replaySessionHeader(handle,ptr,jobs,options){
      assert.equal(handle,1n)
      if(!jobs){
        calls.push('replay')
        if(state.badReplay)throw Error('invalid frame')
        return {}
      }
      assert.equal(ptr,23)
      assert.ok(options.continuing)
      calls.push('scan')
      if(state.failed)throw Error('no prewarm')
      return [state.rejected?Promise.reject(Error('compilation rejected')):blocked]
    },
  }
  const r=new Renderer(1n,driver,null,{scenePainter:true})
  r._live=false
  r._dimensions=()=>[320,180,320,180]
  return {r,calls,resume}
}

test('private discrete navigation replays the real header once before committing the new cursor',async()=>{
  const current=new Game(JSON.stringify(project)),{r,calls,resume}=opening()
  r._game=current
  let probes=0
  r._prewarmLevelPipelines=()=>{probes++;return []}
  const levels=new LevelStream(index,{},{
    policy:bindings.levelPolicy(),now:()=>0,
    asset:async k=>k.endsWith('.json')?new TextEncoder().encode('{}'):Uint8Array.of(0),
    publish(){calls.push('publish')},send(){}})
  let ready
  const entered=new Promise(resolve=>ready=resolve)
  r.commitLevel=(game,staged)=>{
    assert.equal(staged._meta.opening,true)
    staged.free()
    const result=r._admitOpening()
    ready()
    return result
  }
  const change=levels.navigate(current,r,next=>next.reset(7,0,'b'),undefined,'b')
  await Promise.race([entered,change])
  assert.deepEqual(calls,['scan'])
  assert.equal(JSON.parse(current.levelStatus()).id,'a')
  assert.equal(probes,0)
  resume()
  const next=await change
  try{
    assert.equal(JSON.parse(next.levelStatus()).id,'b')
    assert.deepEqual(calls,['scan','replay','publish'])
    r._game=next
    const direct=await r.prepareLevel(next,'b','{}',new Uint8Array(),null,null,true)
    direct.free()
    const ordinary=await r.prepareLevel(next,'b','{}',new Uint8Array(),null,null)
    ordinary.free()
    assert.equal(probes,2)
  }finally{next.free()}
})

test('failed prewarm preserves complete replay, a replay error still propagates',async()=>{
  for(const state of [{rejected:true},{failed:true}]){
    const {r,calls}=opening(state)
    assert.equal(await r._admitOpening(),false)
    assert.deepEqual(calls,['scan','replay'])
  }
  const {r,calls}=opening({failed:true,badReplay:true})
  await assert.rejects(r._admitOpening(),/invalid frame/)
  assert.deepEqual(calls,['scan','replay'])
})

test('a retired renderer never replays a late header',async()=>{
  const {r,calls,resume}=opening()
  const waiting=r._admitOpening()
  r._driver={}
  resume()
  await assert.rejects(waiting,/renderer changed/)
  assert.deepEqual(calls,['scan'])
})

test('a failed admission releases only the staged game and a later retry adopts the new handle',async()=>{
  const owner=new Game(JSON.stringify(project))
  let fail=true,staged,published
  const driver={
    supportsAsyncPipelines:()=>false,
    executeSessionFrame(){if(fail)throw Error('rejected by engine');return {ok:true}},
    resetGpuTimings(){},
  }
  const renderer=new Renderer(1n,driver,null,{scenePainter:true})
  renderer._game=owner
  renderer._gameHandle=owner._handle
  renderer._dimensions=()=>[160,90,160,90]
  const stream=new LevelStream(index,{},{
    policy:bindings.levelPolicy(),now:()=>0,send(){},publish:(bundle,game)=>{published=game}
  })
  stream.fetch=async id=>({id,raw:'{}',base:new Uint8Array(1)})
  const attempt=()=>stream.navigate(owner,renderer,next=>{staged=next;next.reset(7,0,'b')})
  let result
  try {
    owner.command({id:'recorded',tick:1,seat:0,input:{}})
    owner.advance(2)
    const journal=owner.save(),digest=owner.digest()
    await assert.rejects(attempt(),/rejected by engine/)
    assert.throws(()=>staged.tick(),/freed/)
    assert.equal(published,undefined)
    assert.ok(renderer._game===owner,'renderer kept the freed private game')
    assert.equal(renderer._gameHandle,owner._handle)
    assert.equal(renderer._game.save(),journal)
    assert.equal(renderer._game.digest(),digest)
    assert.equal(renderer._game.advance(1),3)
    fail=false
    result=await attempt()
    assert.equal(published,result)
    assert.equal(renderer._game,result)
    assert.equal(renderer._gameHandle,result._handle)
    assert.throws(()=>owner.tick(),/freed/)
    assert.equal(result.advance(1),1)
  } finally {(result||owner).free()}
})
