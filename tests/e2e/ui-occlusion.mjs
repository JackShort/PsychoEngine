// scripts/with-env node tests/e2e/ui-occlusion.mjs
// Render an actual wall and three UI markers. With reverse-Z, the marker
// in front has a greater depth than the wall. The other two share a depth
// behind it but only one opts out of occlusion.
import assert from 'node:assert/strict'
import {execFileSync} from 'node:child_process'
import {mkdtempSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {fileURLToPath} from 'node:url'
import {engineFile,fixture} from '../runtime/harness.mjs'

const home=fileURLToPath(new URL('../..',import.meta.url))
const width=320,height=192

async function check(config){
  await fixture(async(page,errors)=>{
    const frames=await page.evaluate(async({width,height})=>{
      for(const page of meta.pages.slice(1))await load(page.id)
      r.interface_load(await fetchItem('interface.pui'))
      r.interface_apart=true
      const shot=async shift=>{
        const camera={eye:[shift,2,6],target:[shift,2,0],fov:50,scale:1,
          alpha:1,seconds:0,cut:true,clearGi:true,jitter:false}
        const frame={model:{},viewport:{size:[width,height],scale:1,pixelRatio:1,locale:'en'},timeMs:16,events:[]}
        r.interface_frame(JSON.stringify(frame))
        if(!r.draw(g,JSON.stringify(camera)))throw Error('no frame')
        r.interface_layer(g,1,true)
        const pixels=await r.interface_pixels()
        const count=[0,0,0],sums=[0,0,0]
        for(let i=0;i<pixels.length;i+=4){
          if(!pixels[i+3])continue
          for(let j=0;j<3;j++){
            if(pixels[i+j]>128){count[j]++;sums[j]+=i/4%width+.5}
          }
        }
        return {count,x:sums.map((s,i)=>s/count[i]||null),bytes:pixels.byteLength}
      }
      const digest=g.digest()
      const frames=[await shot(0),await shot(.3)]
      if(g.digest()!==digest)throw Error('drawing the interface changed the simulation')
      return frames
    },{width,height})
    console.log('Label pixels in front, behind and with depth=always',frames)
    assert.deepEqual(errors,[])
    for(const frame of frames){
      assert.equal(frame.bytes,width*height*4)
      assert(frame.count[0]>100,'front marker must be visible')
      assert.equal(frame.count[1],0,'the wall must hide the farther marker')
      assert(frame.count[2]>100,'the always-visible marker bypasses depth')
      assert(frame.x[0]<width/2&&frame.x[2]>width/2,'markers must follow the camera projection')
    }
    const pixelsPerUnit=(height/2)/Math.tan(25*Math.PI/180)
    for(const [index,distance] of [[0,3],[2,7]]){
      const movement=frames[0].x[index]-frames[1].x[index]
      assert(Math.abs(movement-.3*pixelsPerUnit/distance)<1.1,'each marker must move with its own parallax')
    }
  },{...config,width,height})
}

const work=mkdtempSync(join(tmpdir(),'ui-occlusion-'))
try{
  const project=join(work,'project')
  const env={...process.env,ENGINE_HOME:home,ENGINE_STATE:join(work,'state')}
  delete env.ENGINE_SESSION
  delete env.ENGINE_SOCKET
  let session
  function call(op,data={}){
    const input=JSON.stringify({session,byHand:true,...data})
    try{
      return JSON.parse(execFileSync(engineFile(home),[op,'-'],{cwd:home,input,env,encoding:'utf8'}))
    }catch(e){throw Error(op+': '+(e.stdout||e.message))}
  }
  call('project.create',{path:project,template:'blank',requestKey:'create'})
  const opened=call('session.open',{project,requestKey:'open'})
  session=opened.session
  const source={version:1,css:`
    screen {width:100%;height:100%;}
    panel {position:absolute; width:14px; height:14px;}
    .front {background:#ff0000;}
    .behind {background:#00ff00;}
    .always {background:#0000ff;}
  `,jsx:`
    function view(v){return <screen id="hud">
      <panel id="front" class="front" world={[-0.6,2,3]}/>
      <panel id="behind" class="behind" world={[0,2,-1]}/>
      <panel id="always" class="always" world={[0.9,2,-1]} depth="always"/>
    </screen>}
  `}
  const {revision}=call('scene.patch',{base:opened.revision,requestKey:'scene',ops:[
    {op:'ui.set',source},
    {op:'create',id:'wall',at:[0,2,0],components:{Visual:{kind:'box',size:[4,3,.25],color:'#503020'}}},
    {op:'component.set',entity:'camera',component:'Transform',value:{translation:[0,2,6]}},
    {op:'component.set',entity:'camera',component:'Camera',value:{target:[0,2,0],fov:50}},
  ]})
  const {id}=call('build.create',{revision,requestKey:'build'})
  const done=call('job.wait',{job:id,timeoutMs:600000})
  assert.equal(done.state,'succeeded',JSON.stringify(done))
  const {build}=done.result
  const {path}=call('export.web',{build,path:'dist/web',requestKey:'web'})
  const app='app-'+build
  await check({root:path,content:app,client:app})
}finally{
  rmSync(work,{force:true,recursive:true})
}
