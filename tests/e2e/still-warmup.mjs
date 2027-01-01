// Measure the real preview warmup against the WebGPU player. Invoke from a
// generated bench-courtyard export with --root, --client and --content.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {authored,fixture} from '../runtime/harness.mjs'
const opts=Object.fromEntries(process.argv.slice(2).map(s=>s.replace(/^--/,'').split('=')))
const source=readFileSync(new URL('../../tools/preview.mjs',import.meta.url),'utf8')
const section=(a,b)=>source.slice(source.indexOf(a),source.indexOf(b,source.indexOf(a)))
const player=section('function installReplay()', '// Run the interface')+
  section('function lensOf(spec)', 'function wavHeader(samples)')
await fixture(async(page,errors)=>{
  const result=await page.evaluate(async player=>{
    const launch=new Function(player+';installReplay();installLevels(false);return drawView')
    const drawView=launch()
    window.shownLevel=levelNow()
    window.previewStep=()=>{}
    const request={spec:{eye:[0,6,11],target:[0,2,0],fov:52},tick:g.tick(),first:true}
    const draw=r.draw.bind(r)
    const settle=window.settleTiles
    const digest=g.digest()
    let frames=null
    window.settleTiles=async(...args)=>{const result=await settle(...args);frames=[];return result}
    const waiting=r.lightSettling.bind(r)
    const stable=r.settling.bind(r)
    r.draw=(game,text)=>{
      const ok=draw(game,text)
      if(frames){
        const {settle=false,cut,clearGi}=JSON.parse(text)
        frames.push({settle,cut,clearGi,waiting:waiting(),busy:stable()})
      }
      return ok
    }
    const record=async (count,first=true)=>{
      frames=first?null:[]
      await drawView({...request,count,first})
      await r.linearPixels(0,0,1,1)
      return frames
    }
    const short=await record(8),still=await record(9),clip=await record(1,false)
    return {short,still,clip,unchanged:g.digest()===digest}
  },player)
  assert.deepEqual(errors,[])
  const {short,still,clip,unchanged}=result
  const bounced=still.filter(f=>f.settle),presented=still.filter(f=>!f.settle)
  console.log(JSON.stringify({short:short.length,bounced:bounced.length,presented:presented.length,clip:clip.length,unchanged}))
  assert(unchanged)
  assert.equal(short.length,8)
  assert(short.every(frame=>!frame.settle))
  assert(short[0].cut && short[0].clearGi)
  assert(bounced.length>0&&bounced.length<=120)
  assert(bounced[0].cut&&bounced[0].clearGi)
  assert(!bounced.at(-1).waiting||bounced.length===120)
  assert(presented.length>=9&&presented.length<=129)
  assert(presented[0].cut&&!presented[0].clearGi)
  assert(presented.slice(-8).every(frame=>!frame.busy)||presented.length===129)
  assert.equal(clip.length,1)
  assert(!clip[0].cut&&!clip[0].settle)
},{width:192,height:128,...authored('bench-courtyard'),...opts})
