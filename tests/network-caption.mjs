// Regression discovered during multiplayer inspection. Use the normal
// single-player overlay with a caption from Mixer and no network shell.
// All runtime bytes come from the sealed game. The test supplies an audio cue.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import fs from 'node:fs'
import path from 'node:path'
import {serve,openGPU,initFixture} from './harness.mjs'

const build=process.env.NETWORK_SECOND_BUILD||process.argv[2]
assert.match(build||'',/^[0-9a-f]{20}$/,'Provide an After Hours build')
const app='app-'+build
const source=path.resolve(process.env.NETWORK_CAPTION_PROJECT||'examples/after-hours','.engine/builds',build)
const client=path.join(source,app)
const hash=file=>createHash('sha256').update(fs.readFileSync(file)).digest('hex')
const report={build,playerSha256:hash(path.join(client,'player_bg.wasm')),interfaceSha256:hash(path.join(source,app,'interface.pui'))}
const browser=await openGPU()
const server=await serve(source,{fixture:true,gzip:false})
try{
  const page=await browser.newPage({viewport:{width:800,height:454}})
  const errors=[]
  page.on('pageerror',e=>errors.push(e.message))
  await page.goto(server.url)
  await initFixture(page,{compact:true,width:800,height:454,client:app,content:app})
  report.bounds=await page.evaluate(async folder=>{
    for(const item of meta.pages)if(item.id!==0)await load(item.id)
    r.interface_load(new Uint8Array(await (await fetch('./'+folder+'/interface.pui')).arrayBuffer()))
    const {Mixer}=await import('./'+folder+'/audio.mjs')
    const labels=[]
    const mixer=new Mixer({cues:{shot:{caption:'Shot released'}}},{sound:false},'fixture',v=>labels.push(v))
    const cue={tick:1,id:'committed',kind:'audio',detail:JSON.stringify({cue:'shot'})}
    mixer.events([cue],1)
    mixer.events([cue],1)
    if(labels.length!==1)throw Error('Unexpected caption delivery')
    const frame=async caption=>{
      r.interface_frame(JSON.stringify({model:{phase:'playing',settings:{captions:true},caption},
        viewport:{size:[800,454]},events:[],timeMs:performance.now()}))
      await draw({...JSON.parse(g.game_camera(1)),alpha:1,selected:[],cut:true})
      const packet=JSON.parse(r.interface_feedback())
      if(packet.errors?.length)throw Error(packet.errors.join('/'))
      return packet.semantics.find(x=>x.name===labels[0])?.bounds
    }
    g.advance(1)
    if(await frame(''))throw Error('Unexpected initial caption')
    return frame(labels[0])
  },app)
  const {width,height,x,y}=report.bounds
  assert(width>50&&width<300&&height>20&&height<60)
  assert(Math.abs(x+width/2-400)<2&&Math.abs(y+height-454*.86)<2)
  assert.deepEqual(errors,[])
  if(process.env.NETWORK_CAPTION_SHOT){
    const file=process.env.NETWORK_CAPTION_SHOT
    await page.screenshot({path:file})
    report.captureSha256=hash(file)
  }
  console.log(JSON.stringify(report))
}finally{
  await browser.close()
  await server.close()
}
