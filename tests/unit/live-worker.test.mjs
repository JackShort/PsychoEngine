// Check development observations against the worker's own module instance.
// No browser, SDK, project directory or GPU needed for this test.
import {test} from 'node:test'
import assert from 'node:assert/strict'
import {readFile} from 'node:fs/promises'
import {Worker} from 'node:worker_threads'
import {once} from 'node:events'

const url=source=>'data:text/javascript;base64,'+Buffer.from(source).toString('base64')
const observer=await readFile(new URL('../../tools/live/worker.mjs',import.meta.url),'utf8')
const player=url(`
  export class Game{
     value=0
     advance_profiled(n){this.value+=n;return this.value}
     tick(){return this.value}
     events(){return '[]'}
  }
  export class Renderer{
     count=0
     draw(){this.count++;return true}
     frame_number(){return this.count}
  }
  export class PlanarRenderer{
     draw(){return true}
     frame_number(){return 72}
  }
`)
const loads=[
 `import {Game,Renderer,PlanarRenderer} from './player.js'
   async function start(){g=new Game()}`,
 `let Renderer,PlanarRenderer
   async function start(){
     const bindings=await import('./player.js')
     const {Game}=bindings
     Renderer=bindings.Renderer
     PlanarRenderer=bindings.PlanarRenderer
     g=new Game()
   }`
]
for(const lazy of [false,true])for(const planar of [false,true]){
  test('development worker observes '+(lazy?'lazy':'static')+' '+(planar?'2D':'3D')+' player bindings',async()=>{
    const module=[
      `import {parentPort} from 'node:worker_threads'
       globalThis.postMessage=packet=>parentPort.postMessage(packet)
       let g,renderer,width=640,height=360,scale=1,fixedProducts=true`,
      loads[+lazy],
      `async function render(){
         g.advance_profiled(7)
         renderer.draw(g,'{"alpha":0.5,"seconds":0.11}')
         postMessage({type:'frame',tick:g.tick()})
       }`,
      observer,
      'if(fixedProducts)throw Error("attached worker retained fixedProducts")',
      'await start()',
      'renderer=new '+(planar?'PlanarRenderer':'Renderer')+'()',
      'await render({sequence:3,observedInput:17})'
    ].join('\n').replaceAll("'./player.js'",JSON.stringify(player))
    const worker=new Worker(new URL(url(module)))
    const [[{tick,observed}],[code]]=await Promise.all([once(worker,'message'),once(worker,'exit')])
    assert.equal(code,0)
    assert.equal(tick,7)
    assert.equal(observed.tick,tick)
    assert.equal(observed.gpuFrame,planar?72:1)
    assert.equal(observed.inputCursor,17)
    assert.deepEqual(observed.sampleTicks,[6,7])
    assert.equal(observed.alpha,.5)
    assert.equal(observed.sequence,3)
  })
}
test('what a hand holds is in the frames, and in no picture that somebody asks for',async()=>{
  const holds=url(`
    export const drawn=[]
    export class Game{advance_profiled(){}tick(){return 1}ledger(){return '{}'}events(){return '[]'}}
    export class Renderer{
      draw(g,text){drawn.push(JSON.parse(text).held?.[0].id??null);return true}
      report(){return JSON.stringify({frame:drawn.length})}
      frame_number(){return drawn.length}
      async resolvedSamples(){return JSON.stringify({gpuFrame:drawn.length,samples:[]})}
    }
    export class PlanarRenderer{draw(){return true}}`)
  const module=[
    `import {parentPort} from 'node:worker_threads'
     globalThis.postMessage=()=>{}
     import {drawn,Game,Renderer,PlanarRenderer} from './player.js'
     let g,renderer,width=640,height=360,scale=1,fixedProducts=true,source={scene:{entities:[]}},suspended=false
     async function start(){g=new Game()}
     async function render(){renderer.draw(g,'{"alpha":0.5,"seconds":0.11}');postMessage({type:'frame',tick:1})}`,
    observer,
    `await start();renderer=new Renderer()
     const frame=()=>render({liveEdit:{held:[{id:'desk'}]}})
     await frame()
     let done=false
     const asked=globalThis.__observeFrame({parts:[],hdrPoints:[[.5,.5]]}).then(v=>{done=true;return v})
     let frames=0
     while(!done&&frames<50){await frame();frames++;await new Promise(r=>setTimeout(r,1))}
     const value=await asked
     await new Promise(r=>setTimeout(r,300))
     await frame()
     parentPort.postMessage({drawn,frames,hdr:value.hdr})`,
  ].join('\n').replaceAll("'./player.js'",JSON.stringify(holds))
  const worker=new Worker(new URL(url(module)))
  const [{drawn,frames,hdr}]=await once(worker,'message')
  assert.ok(frames>=8&&frames<50,'it waits for some frames without the hand: '+frames)
  assert.deepEqual([drawn[0],drawn.at(-1)],['desk','desk'])
  assert.ok(drawn.slice(1,-1).every(id=>id===null));assert.deepEqual(hdr.samples,[])
  await worker.terminate()
})

test('development swaps serialize with frames, preserve the prior build on rejection and follow seeks',async()=>{
  const module=[
    `import {parentPort} from 'node:worker_threads'
     globalThis.postMessage=packet=>parentPort.postMessage(packet)
     let g,renderer,width=640,height=360,scale=1,mustRefresh=false,suspended=false
     let work=Promise.resolve()
     const manifest={build:'a'}`,
    loads[1],
    `async function render(){
       g.advance_profiled(1)
       renderer.draw(g,'{"alpha":0.5,"seconds":0.11}')
       postMessage({type:'frame',tick:g.tick(),refresh:mustRefresh})
       mustRefresh=false
     }`,
    observer,
    `await start()
     g.current=''
     g.edition=()=>g.current
     renderer=new Renderer()
     renderer.replacePluginInput=async(game,tick,json)=>{
       const plan=JSON.parse(json)
       await Promise.resolve()
       if(plan.input.fail)throw Error('synthetic allocation error')
       g.current=plan.inputRevision
       return JSON.stringify({tick,receipt:{to:plan.inputRevision}})
     }
     const swap=globalThis.__replacePluginInput
     const plan={id:'meter',fromBuild:'a',inputBuild:'b',fromRevision:'ra',inputRevision:'rb',input:{}}
     const frame=()=>work=work.then(()=>render({sequence:1,observedInput:0}))
     async function fail(task,msg){
       try{await task}catch(e){if(e.message.includes(msg))return;throw e}
       throw Error('Expected rejection '+msg)
     }
     await frame()
     await fail(swap({...plan,expectedTick:0}),'tick mismatch')
     await fail(swap({...plan,input:{fail:true}}),'allocation error')
     await frame()
     const transcript=await Promise.all([swap({...plan,expectedTick:2}),frame()])
     if(transcript[0].epoch.to!=="rb"||"receipt" in transcript[0])throw Error("reserved request receipt")
     if(transcript[0].afterFrame!==2||transcript[0].rollback.build!=='a')throw Error('wrong receipt')
     await fail(swap(plan),'active input build')
     g.current='ra'
     await frame()
     g.current='rb'
     await swap({...plan,fromBuild:'b',inputBuild:'a',fromRevision:'rb',inputRevision:'ra'})
     await frame()`
  ].join('\n').replaceAll("'./player.js'",JSON.stringify(player))
  const worker=new Worker(new URL(url(module)))
  const frames=[]
  worker.on('message',({tick,observed,refresh})=>frames.push([tick,observed.inputBuild,observed.inputRevision,refresh]))
  const [code]=await once(worker,'exit')
  assert.equal(code,0)
  assert.deepEqual(frames,[
    [1,undefined,undefined,false],[2,undefined,undefined,false],
    [3,'b','rb',true],[4,'a','ra',false],[5,'a','ra',true]
  ])
})
test('development parameter previews are dropped, restored and undone',async()=>{
  const module=[
    `import {parentPort} from 'node:worker_threads'
     globalThis.postMessage=packet=>parentPort.postMessage(packet)
     let g,renderer,width=640,height=360,scale=1,mustRefresh=false,suspended=false
     const manifest={build:'a'}`,
    loads[1],
    'async function render(){}',
    observer,
    `await start()
     const base={boost:2,speed:1},preview={}
     g.describe_params=()=>JSON.stringify({params:Object.fromEntries(Object.keys(base).map(name=>
       [name,name in preview?{value:preview[name],source:'preview'}:{value:base[name],source:'default'}]))})
     g.set_param=(name,json)=>{base[name]=JSON.parse(json)}
     g.set_param_preview=(name,json)=>{
       if(!(name in base))throw Error('unknown '+name)
       preview[name]=JSON.parse(json)
     }
     g.clear_param_preview=name=>{delete preview[name]}
     const steps=[]
     const apply=plan=>{
       let out
       try{out=globalThis.__applyParams(plan)}catch(e){out={error:e.message}}
       steps.push([{...preview},out.rollback,out.clearPreview,out.error])
     }
     apply({values:{speed:4},preview:true})
     apply({preview:true,clearPreview:['speed']})
     apply({values:{speed:4},preview:true})
     apply({values:{boost:3,missing:1},preview:true,clearPreview:['speed']})
     parentPort.postMessage(steps)`
  ].join('\n').replaceAll("'./player.js'",JSON.stringify(player))
  const worker=new Worker(new URL(url(module)))
  const [[steps],[code]]=await Promise.all([once(worker,'message'),once(worker,'exit')])
  assert.equal(code,0)
  assert.deepEqual(steps,[
    [{speed:4},{speed:1},['speed'],undefined],
    [{},{speed:4},[],undefined],
    [{speed:4},{speed:1},['speed'],undefined],
    [{speed:4},undefined,undefined,'unknown missing']
  ])
})

test('coverage errors preserve the observed frame and a later readback still identifies its blocker',async()=>{
  const bindings=url(`
    export class Game {
      value=0
      advance_profiled(n){this.value+=n}
      ended(){return false}
      tick(){return this.value}
      events(){return '[]'}
      motion_sample(){return JSON.stringify({tick:this.value,actors:{meter:{translation:[0,1,0]}}})}
    }
    export class Renderer {
      count=0
      draw(){this.count++;return true}
      frame_number(){return this.count}
      survey(text){
        const [[tag,point]]=JSON.parse(text)
        if(tag!==2000||point[1]!==1)throw Error('unexpected request')
        if(this.count===1)throw Error('no current picture')
        if(this.count===2)return Promise.reject(Error('device unavailable'))
        if(this.count===3)return Promise.resolve('{"rows":[]}')
        if(this.count===4)return Promise.resolve('{"rows":[{"tag":1999}]}')
        return Promise.resolve(JSON.stringify({frame:this.count,width:320,height:180,
          rows:[{tag,centerTag:2001,pixels:14,obstructed:true}]}))
      }
    }
  `)
  const script=[
    `import {parentPort} from 'node:worker_threads'
     import {Game,Renderer} from './player.js'
     const source={scene:{entities:[{id:'meter'},{id:'wall'}]}}
     const g=new Game(),renderer=new Renderer(),width=320,height=180,scale=1
     const packets=[]
     globalThis.postMessage=packet=>packets.push(packet)
     async function render(){
       g.advance_profiled(1)
       renderer.draw(g,'{"alpha":1,"seconds":0.1}')
       postMessage({type:'frame',tick:g.tick()})
     }`,
    observer,
    `globalThis.__watchEntities({ids:['meter'],motion:['meter'],coverage:['meter'],profile:false})
     for(let i=1;i<=6;i++){
       await render({sequence:i})
       await new Promise(resolve=>setImmediate(resolve))
     }
     parentPort.postMessage(packets)`
  ].join('\n').replaceAll("'./player.js'",JSON.stringify(bindings))
  const worker=new Worker(new URL(url(script)))
  const [[packets],[code]]=await Promise.all([once(worker,'message'),once(worker,'exit')])
  assert.equal(code,0)
  assert.deepEqual(packets.map(p=>p.observed?.tick),[1,2,3,4,5,6])
  assert.match(packets[0].observed.surveyUnavailable,/no current picture/)
  const results=packets.flatMap(p=>p.surveys||[])
  assert.deepEqual(results.map(r=>r.frame),[2,3,4,5])
  assert.match(results[0].unavailable,/device unavailable/)
  assert.match(results[1].unavailable,/incomplete subject coverage/i)
  assert.match(results[2].unavailable,/tag mismatch/)
  assert.equal(results[3].gpuFrame,5)
  assert.equal(results[3].subjects.meter.pixels,14)
  assert.equal(results[3].subjects.meter.centerObject,'wall')
})
