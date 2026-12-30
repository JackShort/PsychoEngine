import test from 'node:test'
import assert from 'node:assert/strict'
import {pipelineBatch,compileLater} from '../../web/pipelines.mjs'
import {Renderer} from '../../web/player.mjs'

function device({fail=[]}={}){
  const made=[]
  class Device{
    createRenderPipeline({label}){made.push('now '+label);return {label}}
    createComputePipeline({label}){made.push('now '+label);return {label}}
    async createRenderPipelineAsync({label}){if(fail.includes(label))throw Error(label);made.push('later '+label);return {label,ready:true}}
    async createComputePipelineAsync({label}){made.push('later '+label);return {label,ready:true}}
  }
  return {Device,made}
}

test('a batch compiles every pipeline together and hands them back in order',async()=>{
  const {Device,made}=device({fail:['broken']}),d=new Device(),own=Device.prototype.createRenderPipeline
  const build=()=>[d.createRenderPipeline({label:'a'}),d.createComputePipeline({label:'b'}),d.createRenderPipeline({label:'broken'})]
  const batch=pipelineBatch(Device.prototype)
  batch.collect()
  build()
  assert.deepEqual(batch.progress(),{ready:0,total:3,waiting:['a','b','broken']})
  await batch.compile()
  assert.deepEqual(batch.progress(),{ready:3,total:3,waiting:[]})
  assert.equal(Device.prototype.createRenderPipeline,own,'the device works as usual while it waits')
  batch.replay()
  // One that failed is created again, so its error reaches the renderer.
  assert.deepEqual(build(),[{label:'a',ready:true},{label:'b',ready:true},{label:'broken'}])
  batch.finish()
  assert.equal(Device.prototype.createRenderPipeline,own)
  assert.deepEqual(made,['later a','later b','now broken'])
  assert.equal(pipelineBatch({}),undefined)
})

test('the pipelines a game opened without compile one at a time while it is in use',async t=>{
  const {Device,made}=device(),d=new Device()
  globalThis.GPUDevice=Device
  t.after(()=>{delete globalThis.GPUDevice})
  const left=[3,5,7],taken=[]
  let live=true
  const renderer={
    laterPipeline:()=>left[0],
    createPipeline:kind=>{d.createRenderPipeline({label:kind})},
    admitPipeline(kind){taken.push(d.createRenderPipeline({label:kind}));left.shift();if(kind===5)live=false}
  }
  await compileLater(renderer,()=>live)
  assert.deepEqual(taken,[{label:3,ready:true},{label:5,ready:true}],'a closed renderer is left alone')
  assert.deepEqual(made,['later 3','later 5','later 7'])
})

test('a pipeline that is ready waits until no other call holds the renderer',async t=>{
  const {Device}=device(),d=new Device()
  globalThis.GPUDevice=Device
  t.after(()=>{delete globalThis.GPUDevice})
  const left=[3,5],taken=[]
  let held=false,work=Promise.resolve()
  const free=()=>assert.equal(held,false,'the renderer is in use')
  const renderer={
    laterPipeline(){free();return left[0]},
    createPipeline(kind){free();d.createRenderPipeline({label:kind})},
    admitPipeline(kind){free();taken.push(kind);left.shift()}
  }
  const turn=step=>work=work.then(step)
  const prepareLevel=async()=>{held=true;for(let i=0;i<20;i++)await null;held=false}
  const later=compileLater(renderer,()=>true,turn)
  for(let i=0;i<4;i++)turn(prepareLevel)
  await later
  assert.deepEqual(taken,[3,5])
})

test('a new painter recompiles the same kind instead of admitting a stale surface',async t=>{
  const {Device}=device()
  globalThis.GPUDevice=Device
  t.after(()=>{delete globalThis.GPUDevice})
  let started,finish
  const collecting=new Promise(resolve=>{started=resolve})
  const outstanding=new Promise(resolve=>{finish=resolve})
  const dropped=[],admitted=[]
  const renderer=Object.assign(Object.create(Renderer.prototype),{
    surfaceGeneration:0,
    _driver:{discardSurface:command=>dropped.push(command.surfaceToken)},
    laterPipeline:()=>admitted.length?undefined:3,
    createPipeline(kind){
      const token=this.surfaceGeneration+1
      this._stagedSurface={kind,commands:{surfaceToken:token}}
      if(token===1){started();return outstanding}
    },
    admitPipeline(){
      assert.ok(this._stagedSurface,'stale completion would force synchronous GPU compilation')
      admitted.push(this._stagedSurface.commands.surfaceToken)
      this._stagedSurface=null
    }
  })
  const first=compileLater(renderer,()=>true)
  await collecting
  renderer._replaceSurfaceOwner()
  finish()
  await first
  assert.deepEqual(dropped,[1])
  assert.deepEqual(admitted,[])
  await compileLater(renderer,()=>true)
  assert.deepEqual(admitted,[2])
})

test('without asynchronous pipelines the renderer still gets what it needs, one a call',async()=>{
  const left=[3,5],taken=[]
  const renderer={laterPipeline:()=>left[0],createPipeline:()=>assert.fail('nothing to collect'),admitPipeline:kind=>{taken.push(kind);left.shift()}}
  await compileLater(renderer,()=>true)
  assert.deepEqual(taken,[3])
  await compileLater(renderer,()=>true)
  await compileLater(renderer,()=>true)
  assert.deepEqual(taken,[3,5])
})
