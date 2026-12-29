// Browser capability messages, phone detection and viewport tracking from
// web/support.mjs, with stand-ins for the browser globals.
import test from 'node:test'
import assert from 'node:assert/strict'
import {phone,webgpuIssue,explainFailure,failureText,watchViewport,outputOptions,storeOutput,watchRange,ShownCanvas} from '../../web/support.mjs'

const media=matches=>()=>({matches})
const canvas={transferControlToOffscreen(){}}

test('a phone is a mobile user agent or a small coarse screen without hover', ()=>{
  assert.equal(phone({navigator:{userAgentData:{mobile:true}}}),true)
  assert.equal(phone({navigator:{},matchMedia:media(true),screen:{width:390,height:844}}),true)
  assert.equal(phone({navigator:{},matchMedia:media(true),screen:{width:820,height:1180}}),false,'tablet')
  assert.equal(phone({navigator:{},matchMedia:media(false),screen:{width:390,height:844}}),false,'fine pointer')
  assert.equal(phone({navigator:{userAgentData:{mobile:false}},matchMedia:media(false),screen:{width:1920,height:1080}}),false)
  assert.equal(phone({}),false,'no browser globals')
})

test('a missing WebGPU requirement names its cause', ()=>{
  const ok={isSecureContext:true,navigator:{gpu:{}}}
  assert.equal(webgpuIssue(canvas,ok),null)
  assert.equal(webgpuIssue(canvas,{...ok,isSecureContext:false}).code,'insecure')
  assert.equal(webgpuIssue(canvas,{...ok,navigator:{}}).code,'webgpu')
  assert.equal(webgpuIssue({},ok).code,'offscreen')
  assert.equal(webgpuIssue(undefined,ok).code,'offscreen')
  for(const code of ['insecure','webgpu','offscreen']){
    const issue=webgpuIssue(code==='offscreen'?{}:canvas,
      code==='insecure'?{...ok,isSecureContext:false}:code==='webgpu'?{...ok,navigator:{}}:ok)
    assert.ok(issue.title.length>4&&issue.message.length>40,code)
  }
  assert.match(webgpuIssue(canvas,{...ok,navigator:{}}).message,/Chrome|Safari/)
})

test('adapter and device failures get advice; other errors keep their text', ()=>{
  assert.equal(explainFailure('No suitable graphics adapter found; Backend not available').code,'adapter')
  assert.equal(explainFailure('GPU device lost: destroyed').code,'lost')
  assert.equal(explainFailure('device_lost: No suitable graphics adapter found; ').code,'lost')
  assert.equal(explainFailure('WebGPU is not supported').code,'webgpu')
  assert.equal(explainFailure('WebGPU validation error: bind group mismatch'),null)
  assert.equal(explainFailure('Runtime stopped'),null)
  assert.equal(explainFailure(undefined),null)

  const adapter=failureText('No suitable graphics adapter found; ')
  assert.equal(adapter.title,'Graphics unavailable')
  assert.ok(adapter.gpu)
  const own=failureText(new Error('Saved game is damaged'),'Loading interrupted',12)
  assert.deepEqual(own,{code:'other',title:'Loading interrupted',message:'Saved game i',gpu:false})
  assert.equal(failureText({code:'webgpu'}).title,'WebGPU required')
  assert.equal(failureText('').message,'The game could not be loaded.')
})

class Target {
  constructor(){this.listeners=new Map()}
  addEventListener(name,f){this.listeners.set(name,[...(this.listeners.get(name)||[]),f])}
  removeEventListener(name,f){this.listeners.set(name,(this.listeners.get(name)||[]).filter(g=>g!==f))}
  fire(name){for(const f of this.listeners.get(name)||[])f()}
  count(){return [...this.listeners.values()].reduce((n,l)=>n+l.length,0)}
}
function fakeWindow(){
  const env=new Target()
  env.innerWidth=390;env.innerHeight=844
  env.screen={orientation:new Target()}
  env.visualViewport=new Target()
  const timers=new Map();let next=1
  env.setTimeout=(f,ms)=>{timers.set(next,{f,ms});return next++}
  env.clearTimeout=id=>timers.delete(id)
  env.run=()=>{const due=[...timers.entries()];timers.clear();for(const [,t] of due)t.f()}
  env.pending=()=>timers.size
  return env
}

test('viewport changes call back once per new size, including late rotations', ()=>{
  const env=fakeWindow();let calls=0
  const stop=watchViewport(()=>calls++,env)
  env.fire('resize')
  assert.equal(calls,1,'every resize still calls, as before')
  // A rotation whose new size is only reported after a delay.
  env.screen.orientation.fire('change')
  assert.equal(calls,1,'size unchanged so far')
  env.innerWidth=844;env.innerHeight=390
  env.run()
  assert.equal(calls,2,'the delayed check sees the rotated size')
  env.fire('orientationchange');env.run()
  assert.equal(calls,2,'no change, no call')
  env.innerHeight=340;env.visualViewport.fire('resize')
  assert.equal(calls,3,'visual viewport resize with a new size')
  env.visualViewport.fire('resize')
  assert.equal(calls,3)
  env.screen.orientation.fire('change')
  assert.ok(env.pending()>0)
  stop()
  assert.equal(env.pending(),0,'timers cleared')
  assert.equal(env.count()+env.screen.orientation.count()+env.visualViewport.count(),0,'listeners removed')
  env.fire('resize')
  assert.equal(calls,3)
})

test('viewport watching works without the newer viewport APIs', ()=>{
  const env=new Target();let calls=0
  env.innerWidth=800;env.innerHeight=600;env.setTimeout=setTimeout;env.clearTimeout=clearTimeout
  const stop=watchViewport(()=>calls++,env)
  env.fire('resize')
  assert.equal(calls,1)
  stop()
})

test('the output choice defaults to auto, keeps a stored mode and sends the display range', ()=>{
  const store=new Map()
  const localStorage={getItem:k=>store.get(k)??null,setItem:(k,v)=>store.set(k,v)}
  let listener
  const env={localStorage,matchMedia:q=>({matches:q==='(dynamic-range: high)',addEventListener:(_,f)=>{listener=f}})}
  assert.deepEqual(outputOptions(env),{output:'auto',displayRange:'high'})
  assert.equal(storeOutput('hdr',env),true)
  assert.deepEqual(outputOptions(env),{output:'hdr',displayRange:'high'})
  assert.equal(storeOutput('bright',env),false,'unknown mode')
  assert.equal(outputOptions(env).output,'hdr')
  store.set('game.renderer.output','bright')
  assert.equal(outputOptions(env).output,'auto','a damaged value falls back')
  assert.deepEqual(outputOptions({}),{output:'auto',displayRange:'standard'},'no browser globals')
  const seen=[]
  watchRange(o=>seen.push(o),env)
  listener()
  assert.deepEqual(seen,[{output:'auto',displayRange:'high'}])
  assert.doesNotThrow(()=>watchRange(()=>{},{}))
  const blocked={get localStorage(){throw Error('denied')},matchMedia:media(false)}
  assert.deepEqual(outputOptions(blocked),{output:'auto',displayRange:'standard'},'storage refused')
})

test('another canvas takes the place of the element, which keeps its focus and pointer', t=>{
  const page=[]
  const node=name=>({name,style:{opacity:''},offsetLeft:4,offsetTop:8,offsetWidth:640,offsetHeight:360,
    setAttribute(){},transferControlToOffscreen(){return name},
    before(other){page.splice(page.indexOf(this),0,other)},remove(){page.splice(page.indexOf(this),1)}})
  let made=0,sizes
  const element=node('own')
  element.ownerDocument={createElement:()=>node('canvas '+ ++made)}
  page.push(element)
  const globals={
    getComputedStyle:()=>({zIndex:'3',objectFit:'contain',objectPosition:'50% 50%',borderRadius:'0px'}),
    ResizeObserver:class{constructor(changed){sizes=this;this.changed=changed}observe(){}disconnect(){this.closed=true}},
  }
  for(const [name,value] of Object.entries(globals)){
    globalThis[name]=value
    t.after(()=>delete globalThis[name])
  }
  const names=()=>page.map(n=>n.name)
  const shown=new ShownCanvas(element)
  shown.show()
  assert.deepEqual(names(),['own'],'nothing to show yet')
  assert.equal(shown.renew(),'canvas 1')
  assert.deepEqual(page.map(n=>n.style.opacity),['0',''],'the last picture stays until the new one is there')
  shown.show()
  assert.deepEqual(page.map(n=>n.style.opacity),['','0'])
  assert.deepEqual({...page[0].style},{opacity:'',position:'absolute',margin:'0',pointerEvents:'none',zIndex:'3',objectFit:'contain',
    objectPosition:'50% 50%',borderRadius:'0px',left:'4px',top:'8px',width:'640px',height:'360px'})
  element.offsetWidth=800
  sizes.changed()
  assert.equal(page[0].style.width,'800px')
  // One that never came to be shown is replaced as well.
  shown.renew()
  assert.equal(shown.renew(),'canvas 3')
  assert.deepEqual(names(),['canvas 1','canvas 3','own'])
  shown.show()
  assert.deepEqual(names(),['canvas 3','own'])
  shown.remove()
  assert.deepEqual(names(),['own'])
  assert.equal(element.style.opacity,'')
  assert.ok(sizes.closed)
})
