// An authored compute and post pair on the physical WebGPU presentation.
import {serve, openGPU} from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import {copyFile,mkdtemp,rm,writeFile} from 'node:fs/promises'
import {join,resolve} from 'node:path'
import {tmpdir} from 'node:os'

const client = resolve(process.argv[2] || 'target/client')
const dir = await mkdtemp(join(tmpdir(), 'pe-web-graph-'))
let host,browser
try {
  for(const file of ['player.js','player_bg.wasm']) await copyFile(join(client,file),join(dir,file))
  await writeFile(join(dir,'index.html'), '<!doctype html><link rel="icon" href="data:,"><canvas width="256" height="144"></canvas>')
  host=await serve(dir)
  browser=await openGPU()
  const page=await browser.newPage()
  const errors=[]
  page.on('console',event=>{if(event.type()==='error') errors.push(event.text().slice(0,320))})
  page.on('pageerror',error=>errors.push(error.message))
  await page.goto(host.url)
  const result = await page.evaluate(async () => {
    const p = await import('./player.js')
    await p.default()
    const gpu = {
      version:1,
      budget:{width:1920,height:1080,bytes:67108864,operationsPerPixel:256},
      materials:[{id:'pulse',terrain:true,params:[.1,.2,.3,.4],
        source:'return SurfaceOutput(p.params.rgb, p.params.w, p.metallic, vec3f(0.));'}],
      passes:[
        {id:'choose',stage:'compute',inputs:['scene'],output:'base',params:[.05,.02,.01,1],source:'return p.params.rgb;'},
        {id:'grade',stage:'post',inputs:['base'],output:'graded',params:[1,0,0,1],source:'return p.color + p.params.rgb;'},
      ],
    }
    const script = 'pub fn step(_state: str, _input: str) -> Result<str, str> { .Ok('+
      JSON.stringify(JSON.stringify({state:{},passes:{grade:[0,0,1,1]}}))+') }'
    const entities = [{id:'eye',name:'Eye',components:{Transform:{translation:[0,4,8]}, Camera:{target:[0,0,0],fov:50}}}]
    const world={game:{schema:1,id:'grade',name:'Grade',scene:'main',seed:7,rules:'game',gpu,
      terrain:{form:'flat',water:'dry'},environment:{vegetation:0},play:{state:{},controls:{move:false,actions:[]}}},
      scene:{schema:1,scene:'main',entities},assets:{},scripts:{game:script}}
    const game=new p.Game(JSON.stringify(world),new TextEncoder().encode(script))
    const base=new Uint8Array(20)
    new DataView(base.buffer).setUint32(0,0x41525431,true)
    const meta={version:1,pages:[{id:0,name:'foundation',digest:p.blake3Hex(base),
      vertexCount:0,indexCount:0,visualVertices:0,visualIndices:0,visualBlocks:0,
      clusterCount:0,bytes:base.length,sphere:[0,0,0,1],priority:0,parts:[]}],
      materials:[],proxies:[],lights:[],labels:{}}
    const surface=document.querySelector('canvas').transferControlToOffscreen()
    const r=await p.Renderer.connect(surface,game,JSON.stringify(meta),base,false,256,144,1,false)
    async function sample(){
      const before=game.digest()
      for(let i=0;i<2;i++){
        await new Promise(requestAnimationFrame)
        if(i===1)r.capturePresented()
        r.draw(game,{eye:[0,4,8],target:[0,0,0],fov:50,seconds:game.tick()/60,alpha:1,cut:true,jitter:false,live:true})
      }
      const pixels=await r.presentedPixels(),at=(72*256+128)*3
      if(before!==game.digest())throw Error('drawing changed the game')
      return Array.from(pixels.slice(at,at+3))
    }
    const red=await sample()
    game.advance(2)
    const blue=await sample()
    const report=JSON.parse(r.report())
    return {red,blue,graphics:report.graphics,tick:game.tick()}
  })
  console.log(JSON.stringify(result),errors.slice(0,4))
  assert.equal(result.tick,2)
  assert.ok(result.red[0]>.5 && result.red[0]>result.red[2]*2)
  assert.ok(result.blue[2]>.5 && result.blue[2]>result.blue[0]*2)
  assert.equal(result.graphics.enabled,true)
  const {stages,allocationPlan}=result.graphics
  assert.deepEqual(stages.map(s=>s.id),['pulse','choose','grade'])
  assert.deepEqual(stages.slice(1).map(s=>s.executing),[true,true])
  assert.deepEqual(allocationPlan.order,['choose','grade'])
  assert.equal(allocationPlan.physicalBytes,2*256*144*8)
  assert.deepEqual(allocationPlan.resources.map(s=>s.format),['rgba16float','rgba16float'])
  assert.equal(result.graphics.overBudget,false)
  assert.equal(errors.length,0)
} finally {
  await browser?.close()
  await host?.close()
  await rm(dir,{recursive:true,force:true})
}
