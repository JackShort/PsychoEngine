// Drive the exported mixer and real worklet from a controlled device clock.
// Usage: node tests/e2e/audio-graph-pause.mjs target/client
import assert from 'node:assert/strict'
import {openPlayer,send,capture,power,play} from '../runtime/sound-player.mjs'

const {SoundPlayer}=await openPlayer(process.argv[2])
const prefs={sound:true,volume:.76}
const config={
  parameters:{speed:{default:.25,min:0,max:1,smoothMs:20}},
  graphs:{wind:{continuous:true,bus:'ambient',gain:.3,fade:.01,
    nodes:[{id:'tone',type:'oscillator',hz:{parameter:'speed',scale:500,bias:150}}]}}
}
const stream=m=>{
  const report=JSON.parse(m.inspect())
  assert.deepEqual(report.errors||[],[])
  return report.stream??report.graphs.continuous.state
}
const event=(tick,detail,voice)=>({kind:'audio',tick,voice,id:voice,detail:JSON.stringify(detail)})
const silent=pcm=>assert(pcm.every(x=>x===0))
let Processor
globalThis.registerProcessor=(_,klass)=>{Processor=klass}
globalThis.AudioWorkletProcessor=class{constructor(){this.port={}}}
await import('../../web/audio-worklet.mjs')

function render(rate,pause,queued){
  const m=new SoundPlayer(JSON.stringify({base:config,prefs,rate}))
  try {
    const output=new Processor()
    let frames=0,generation=0
    const line={postMessage:ack=>{
      assert.equal(ack.generation,generation)
      assert.equal(ack.missing,undefined)
      frames-=ack.accepted
    }}
    output.port.onmessage({data:{line}})
    const write=data=>line.onmessage({data})
    function fill(){
      if(!queued)return
      for(;;){
        const n=m.packetSize(frames,0)
        if(!n)break
        write({pcm:m.render(n)})
        frames+=n
      }
    }
    const issue=command=>{
      const reply=send(m,command)
      if(reply.hold!==undefined)write({hold:reply.hold})
      if(reply.flush){frames=0;write({reset:++generation})}
      fill()
      return reply
    }
    const scene=(phase,tick)=>issue({op:'scene',phase,tick})
    function block(){
      if(!queued)return capture(m,128)
      const lanes=[new Float32Array(128),new Float32Array(128)]
      assert(output.process([],[lanes]))
      fill()
      return lanes[0]
    }
    m.begin()
    scene('playing',0)
    issue({op:'play',cue:'wind',event:{instance:'outside'}})
    for(let i=0;i<29;i++)block()
    assert(block().some(x=>Math.abs(x)>.001))
    assert.equal(stream(m).active[0].instance,'outside')
    // One parameter change is underway, another pending at the pause.
    const parameter=(tick,value)=>issue({op:'state',state:{},tick,events:[event(tick,{parameter:'speed',value})]})
    parameter(6,.5)
    block()
    parameter(7,1)
    if(pause){
      const before=stream(m)
      const backlog=frames
      assert.equal(scene('paused',8).hold,true)
      if(pause==='settings'){
        issue({op:'settings',prefs:{...prefs,sound:false}})
        issue({op:'settings',prefs})
        issue({op:'suspend'})
        issue({op:'resume'})
      }
      for(let i=0;i<73;i++)silent(block())
      assert.deepEqual(stream(m),before)
      assert.equal(frames,backlog)
      assert.equal(scene('playing',8).hold,false)
    }
    const samples=Array.from({length:32},block)
    assert(samples[0].some(x=>x!==0))
    assert.equal(stream(m).parameters.speed.target,1)
    assert.equal(stream(m).edits,2)
    assert.equal(JSON.parse(m.inspect()).underruns,0)
    issue({op:'state',tick:12,state:{},events:[event(12,{stop:'outside'})]})
    for(let i=0;i<65;i++)block()
    assert.deepEqual(stream(m).active,[])
    assert.equal(stream(m).edits,2,'a parameter command must only be applied once')
    for(const [phase,tick,jump] of [['menu',0,false],['playing',0,false],['playing',8,true]]){
      scene('playing',0)
      issue({op:'play',cue:'wind',event:{instance:'outside'}})
      for(let i=0;i<20;i++)block()
      assert.equal(stream(m).active.length,1)
      scene('paused',8)
      if(jump){
        const jumped=issue({op:'state',state:{},events:[],jump:true,tick})
        assert.notEqual(jumped.hold,false)
        assert.equal(m.packetSize(0,0),0)
        silent(block())
      }
      scene(phase,tick)
      const after=block()
      assert.deepEqual(stream(m).active,[])
      silent(after)
    }
    output.port.onmessage({data:{close:true}})
    assert.equal(output.process([],[]),false)
    return samples
  } finally {m.free()}
}

function muffled(){
  const nodes=[{id:'n',type:'noise',seed:3}]
  const base={
    graphs:{hiss:{duration:.05,gain:.3,fade:0,nodes},hum:{continuous:true,gain:.3,fade:.2,nodes}},
    graphMix:{spatial:{occlusion:{default:{transmission:.1,lowpass:800}}}}
  }
  const m=new SoundPlayer(JSON.stringify({base,prefs,rate:48000}))
  try {
    play(m,1)
    const heard={}
    const block=()=>{
      const pcm=capture(m,128)
      for(const v of stream(m).active)if(v.voice)(heard[v.voice]??=[]).push(v.obstruction[0])
      return power(pcm,0)+power(pcm,1)
    }
    const sum=n=>Array.from({length:n},block).reduce((a,b)=>a+b)
    const at=[0,0,-3],obstruction=[.1,800,0,20000]
    const state=(tick,events=[],acoustics=[],jump=false)=>send(m,{op:'state',tick,state:{camera:{eye:[0,0,0],target:[0,0,-1]}},events,acoustics,jump})
    const scene=(phase,tick)=>send(m,{op:'scene',phase,tick})
    const start=(detail,voice,row)=>state(1,[event(1,{at,...detail},voice)],row?[{voice,obstruction}]:[])
    start({cue:'hiss'},'v0',false)
    const open=sum(40)
    start({cue:'hiss'},'v1',true)
    const boxed=sum(40)
    assert(boxed>0&&open>10*boxed,`${boxed} of ${open} came through the wall`)
    start({cue:'hum',instance:'h'},'v2',true)
    sum(40)
    send(m,{op:'settings',prefs:{...prefs,sound:false}})
    const before=heard.v2.length
    send(m,{op:'settings',prefs})
    sum(40)
    assert(heard.v2.length>before+20)
    // A replacement plays in the open while the previous voice releases.
    const stop=id=>state(1,[{...event(1,{stop:'h'}),id}])
    stop('s1')
    start({cue:'hum',instance:'h',at:[4,0,0]},'v3',false)
    sum(8)
    state(1,[],[{voice:'v2',obstruction:[.05,800,0,20000]},{voice:'v3',obstruction:[1,20000,0,20000]}])
    sum(40)
    const voices=()=>stream(m).active
    assert.deepEqual(voices().map(v=>[v.voice,v.stop!=null]),[['v2',true],['v3',false]])
    assert(heard.v2.at(-1)<.08&&Math.min(...heard.v3)===1)
    stop('s2')
    sum(90)
    assert.deepEqual(voices(),[])
    assert.equal(Math.min(...heard.v0),1)
    for(const name of ['v1','v2'])assert(Math.max(...heard[name])<.1001,`${name} opened at ${Math.max(...heard[name])}`)
    // Seeking restores sustaining voices. History is silent, and a new
    // occurrence of the same cue is accepted exactly once after the seek.
    const hiss={cue:'hiss',at},wind={cue:'hum',instance:'wind',at}
    const past=[event(20,wind),event(50,{...wind,instance:'rain'}),event(60,{stop:'rain'}),event(95,hiss)]
    for(const phase of ['playing','paused','menu']){
      scene('menu',0)
      scene('playing',1)
      state(95,[past[3]])
      state(105,[event(105,hiss)])
      state(200,[event(150,{stop:'wind'}),event(150,{cue:'hum',instance:'snow'})])
      sum(375)
      scene(phase,phase==='menu'?0:200)
      sum(375)
      state(100,past,[],true)
      scene('playing',100)
      sum(190)
      assert.deepEqual(voices().map(v=>v.instance),['wind'],phase)
      state(100,[past[3]],[],true)
      sum(375)
      assert.equal(sum(40),0,`a sound of the past came back from ${phase}`)
      state(105,[event(105,hiss)])
      assert(sum(75)>0,`the hiss at 105 stayed silent from ${phase}`)
      state(105,[event(105,hiss)])
      assert.equal(sum(75),0,`the hiss at 105 sounded twice from ${phase}`)
    }
  } finally {m.free()}
}

for(const rate of [48000,44100]){
  for(const queued of [false,true]){
    const reference=render(rate,false,queued)
    for(const pause of ['plain','settings'])assert.deepEqual(render(rate,pause,queued),reference)
  }
}
muffled()

// Timing history must stay bounded, retain the last accepted starts, and
// agree with the real signal reaching the device.
{
  const base={cues:{tap:'click'},graphs:{meter:{duration:.02,gain:.1,nodes:[{id:'probe',type:'oscillator',hz:420}]}}}
  const m=new SoundPlayer(JSON.stringify({base,prefs,rate:48000}))
  try{
    play(m)
    let peak=0
    for(let tick=1;tick<=72;tick++){
      send(m,{op:'state',tick,events:[event(tick,{cue:'meter',offsetSamples:19},'meter-'+tick)]})
      const pcm=m.render(800)
      for(const v of pcm)peak=Math.max(peak,Math.abs(v))
    }
    const {graphs,history,errors}=JSON.parse(m.inspect())
    assert.deepEqual(errors,[])
    assert.equal(graphs.scheduled,72)
    assert.equal(graphs.dropped,0)
    assert.equal(history.length,48)
    assert.equal(graphs.history.length,32)
    assert.equal(history[0].tick,25)
    assert.equal(graphs.history[0].tick,41)
    for(const row of history){
      assert.equal(row.cue,'meter')
      assert.equal(row.eventSample,row.tick*800+19)
      assert(Number.isSafeInteger(row.clockSample))
      assert.equal(row.sourceClipped,0)
    }
    assert.equal(graphs.clips.length,1)
    assert.equal(graphs.clips[0].id,'meter')
    assert.ok(graphs.clips[0].digest.length>0)
    assert(peak>.00001)
    assert(Math.abs(graphs.meters.master.peak-peak)<1e-6)
    assert.equal(graphs.meters.master.clipped,0)
    // The graph inspector retains its own starts when ordinary cues displace
    // them from the general history. Then a second graph burst wraps the ring.
    for(let tick=73;tick<=208;tick++){
      const cue=tick>130&&tick<=146?'meter':'tap'
      send(m,{op:'state',tick,events:[event(tick,{cue},'cue-'+tick)]})
      m.render(800)
      if(tick===130||tick===208){
        const snapshot=JSON.parse(m.inspect())
        const expected=tick===130?graphs.history.map(row=>row.tick):
          [...Array.from({length:16},(_,i)=>57+i),...Array.from({length:16},(_,i)=>131+i)]
        assert.deepEqual(snapshot.graphs.history.map(row=>row.tick),expected)
        assert.equal(snapshot.history.length,48)
        assert.ok(snapshot.history.every(row=>row.cue==='tap'))
      }
    }
  }finally{m.free()}
}
console.log('Audio graph pause, resume, stop, reset, jump, first obstruction, history and meters passed')
