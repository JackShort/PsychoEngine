// A spatial bank in a network room. The browser's network page joins as a
// player and the host grants ticks. The page's mixer must place the game's
// sounds in its audio worklet and measure them against the peer's game, as
// single-player does. Run by tests/spatial-live.py.
import {openGPU,observe} from './harness.mjs'
import {spawnSync} from 'node:child_process'
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
const args=JSON.parse(readFileSync(process.argv[2]))
const {ticks}=args
function engine(op,value){
  const p=spawnSync(args.engine,[op,JSON.stringify({session:args.session,...value})],{encoding:'utf8',timeout:60000})
  if(p.status)throw Error(op+' '+p.stdout.slice(0,800)+p.stderr.slice(0,400))
  return JSON.parse(p.stdout)
}
let browser
try{
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:800,height:496}})
  const problems=observe(page)
  // The page asks for transport.json, which only a WebSocket or relay host serves.
  const missing=[]
  page.on('response',r=>{if(r.status()>=400)missing.push(new URL(r.url()).pathname.split('/').pop())})
  await page.goto(args.url)
  await page.fill('#invitation',args.invitation)
  await page.click('#join')
  const inspect=()=>page.evaluate(async()=>(await import('./network-session.mjs')).inspect())
  async function until(what,test){
    let s
    for(let i=0;i<1200;i++){
      s=await inspect()
      if(s.failure||s.phase==='error')throw Error(JSON.stringify([s.failure,s.errors]))
      if(test(s))return s
      await new Promise(r=>setTimeout(r,25))
    }
    throw Error('The network page never reached '+what+' '+JSON.stringify({phase:s?.phase,tick:s?.tick,audio:s?.effects?.audio?.errors}))
  }
  // The worklet stream and the probe are both ready before the first sound.
  await until('the room',s=>s.phase==='playing'&&s.effects?.audio?.graphs?.continuous?.ready&&s.effects.occlusion)
  engine('network.play',{network:args.network,listener:args.listener,ticks:ticks.end+30,requestKey:'spatial-play'})
  const lowest={},voices={}
  let starts=0
  const last=await until('the end of the scene',s=>{
    const audio=s.effects.audio,stream=audio.graphs.continuous
    for(const row of audio.history||[])if(row.placed)voices[row.tick]=row.instance
    starts=stream.state?.starts??starts
    for(const v of stream.state?.active||[]){
      if(v.obstruction&&!(lowest[v.instance]?.[0]<=v.obstruction[0]))lowest[v.instance]=v.obstruction
    }
    return s.tick>=ticks.end+20
  })
  const of=id=>lowest[voices[ticks[id]]]
  const proof={tick:last.tick,starts,placed:Object.keys(voices).length,occlusion:last.effects.occlusion,
    boxed:of('boxed'),open:of('open'),side:of('side'),knock:of('knock'),hum:lowest.h}
  assert(missing.every(name=>name==='transport.json'),JSON.stringify(missing))
  assert.deepEqual(problems.filter(p=>!(missing.length&&/status of 404/.test(p))),[])
  assert.deepEqual(last.errors,[])
  assert.deepEqual(last.effects.audio.errors,[])
  assert.equal(last.effects.occlusion.error,null)
  // Four clips with a position and the sustained voice, all in the stream.
  assert.equal(starts,5)
  assert.equal(proof.placed,4)
  // Only rows measured against the peer's game can have closed these voices.
  for(const id of ['boxed','knock','hum'])assert(proof[id]&&proof[id][0]<=.2+1e-4&&proof[id][1]<=1000+1e-3,id+' '+JSON.stringify(proof))
  for(const id of ['open','side'])assert(proof[id]&&proof[id][0]===1,id+' '+JSON.stringify(proof))
  console.log(JSON.stringify(proof))
}finally{
  await browser?.close()
}
