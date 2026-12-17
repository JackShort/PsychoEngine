// Exercise the exported loader's clean-cache retry and user-activation paths.
// Chromium runs only the sealed player. All responses are local to this test.
import assert from 'node:assert/strict'
import fs from 'node:fs'
import path from 'node:path'
import {serve,openGPU} from './harness.mjs'

const [input,out]=process.argv.slice(2)
if(!out)throw Error('Use node tests/startup-integrity.mjs <receipt folder or export> <output.json>')
const read=name=>JSON.parse(fs.readFileSync(name))
const receipt=path.join(input,'author.json')
const root=fs.existsSync(receipt)?read(receipt).export:input
const manifest=read(path.join(root,'manifest.json'))
const raw=fs.readFileSync(path.join(root,manifest.files['player_bg.wasm'].path))
const changed=Buffer.from(raw)
changed[changed.length-1]^=1
const report={build:manifest.build,scenarios:[]}
const server=await serve(root,{cache:false})
const browser=await openGPU()
const controls=page=>page.evaluate(async()=>{
  const {inspect}=await import(document.querySelector('script[type=module]').src)
  const {ui,phase,audio,errors}=inspect()
  return {nodes:ui.semantics,phase,audio,errors}
})
async function scenario(test){
  const page=await browser.newPage({viewport:{width:1100,height:660},serviceWorkers:'block'})
  const result={name:test.name,loads:0,uncaught:[],external:[],dialogs:[]}
  page.on('pageerror',e=>result.uncaught.push(e.message))
  page.on('request',r=>{
    const u=new URL(r.url())
    if(['http:','https:'].includes(u.protocol)&&u.origin!==new URL(server.url).origin)result.external.push(u.origin)
  })
  page.on('dialog',async d=>{result.dialogs.push(d.type());await d.dismiss()})
  try{
    await page.addInitScript(({sound})=>{
      localStorage.setItem('game.renderer.profile','compact')
      const events=window.outputEvents=[]
      addEventListener('pointerdown',()=>events.push('input'),true)
      const Constructor=window.AudioContext
      if(sound==='legacy')Object.defineProperty(Constructor.prototype,'setSinkId',{value:undefined})
      if(sound==='reject')Object.defineProperty(Constructor.prototype,'setSinkId',{
        value:async()=>{events.push('fallback');throw Error('Audio route unavailable')}
      })
      window.AudioContext=new Proxy(Constructor,{
        construct(target,args,newTarget){
          const silent=args[0]?.sinkId?.type==='none'
          events.push(silent?'none':'output')
          if(silent&&sound==='gesture')throw Error('Requires user activation')
          return Reflect.construct(target,args,newTarget)
        }
      })
    },test)
    await page.route('**/player_bg.wasm',async route=>{
      const attempt=++result.loads
      const respond=(body=raw,contentType='application/wasm')=>route.fulfill({body,contentType,status:200})
      if(test.corrupt==='always'||(test.corrupt==='once'&&attempt===1))return respond(changed)
      if(test.corrupt==='short')return respond(raw.subarray(0,32))
      if(test.corrupt==='missing'&&attempt===1)return route.fulfill({status:404,body:''})
      if(test.wrongMime)return respond(raw,'application/octet-stream')
      return route.continue()
    })
    await page.goto(server.url)
    await page.waitForFunction(()=>['failure','menu'].includes(document.body.dataset.phase))
    result.phase=await page.evaluate(()=>document.body.dataset.phase)
    assert.equal(result.loads,test.corrupt?2:1,test.name)
    if(test.message){
      assert.equal(result.phase,'failure',test.name)
      result.message=await page.locator('#startup').innerText()
      assert.ok(result.message.includes(test.message),result.message)
      assert.ok(result.message.includes('player_bg.wasm'),result.message)
      assert.deepEqual(await page.evaluate(()=>window.outputEvents),[])
    }else{
      assert.equal(result.phase,'menu',await page.locator('#startup').textContent())
      const state=await controls(page)
      assert.equal(state.audio.state,'locked')
      assert.equal(state.audio.running,false)
      const start=manifest.presentation?.workload?.start||'begin'
      const id=state.nodes.find(n=>n.id===start&&n.interactive&&!n.disabled)
      assert.ok(id?.bounds,'expected playable button '+start)
      const {x,y,width,height}=id.bounds
      await page.mouse.click(x+width/2,y+height/2)
      await page.waitForFunction(async()=>{
        const {inspect}=await import(document.querySelector('script[type=module]').src)
        const state=inspect()
        return state.tick>=12&&state.phase==='playing'&&state.audio.state==='running'
      })
      result.output=await page.evaluate(()=>window.outputEvents)
      assert.ok(result.output.includes('input'))
      assert.ok(!result.output.slice(0,result.output.indexOf('input')).includes('output'))
      if(test.sound==='legacy')assert.deepEqual(result.output,['input','output'])
      if(test.sound==='gesture')assert.equal(result.output.at(-1),'output')
      if(test.sound==='reject'&&result.output.includes('none')){
        assert.ok(result.output.includes('fallback'))
        assert.equal(result.output.at(-1),'output')
      }
      const after=await controls(page)
      assert.deepEqual(after.errors,[])
      result.playing=after.phase
    }
    assert.deepEqual(result.uncaught,[])
    assert.deepEqual(result.external,[])
    assert.deepEqual(result.dialogs,[])
    console.log(test.name,result.phase,result.loads,result.output??'')
    report.scenarios.push(result)
  }finally{await page.close()}
}
try{
  await scenario({name:'same length mismatch',corrupt:'always',message:'Content has changed'})
  await scenario({name:'truncation',corrupt:'short',message:'Incomplete file'})
  await scenario({name:'recover transient mismatch',corrupt:'once'})
  await scenario({name:'recover first fetch failure',corrupt:'missing',sound:'gesture'})
  await scenario({name:'compile fallback and legacy audio',wrongMime:true,sound:'legacy'})
  await scenario({name:'silent sink fallback',sound:'reject'})
  fs.writeFileSync(out,JSON.stringify(report,null,2)+'\n')
}finally{await browser.close();await server.close()}
