// Run the exported mixer's actual worklet and Wasm bank on a controllable
// hardware clock. Usage: node tests/e2e/audio-graph-pause.mjs target/client
import assert from 'node:assert/strict'
import {copyFileSync,mkdtempSync,readFileSync,rmSync} from 'node:fs'
import {tmpdir} from 'node:os'
import {join} from 'node:path'
import {pathToFileURL} from 'node:url'

const base=process.argv[2]||'target/client'
const root=mkdtempSync(join(tmpdir(),'player-pause-'))
try{
  for(const name of ['audio.mjs','audio-graphs.mjs','audio-worklet.mjs','audio-utf8.mjs'])
    copyFileSync(new URL('../../web/'+name,import.meta.url),join(root,name))
  copyFileSync(join(base,'player.js'),join(root,'player.js'))
  const {Mixer}=await import(pathToFileURL(join(root,'audio.mjs')))
  const wasm=new WebAssembly.Module(readFileSync(join(base,'player_bg.wasm')))
  const config={
    parameters:{speed:{default:.25,min:0,max:1,smoothMs:20}},
    graphs:{wind:{continuous:true,bus:'ambient',gain:.3,fade:.01,
      nodes:[{id:'tone',type:'oscillator',hz:{parameter:'speed',scale:500,bias:150}}]}}
  }
  let Processor,processor
  globalThis.registerProcessor=(_,klass)=>{Processor=klass}
  globalThis.AudioWorkletProcessor=class{
    constructor(){this.port={postMessage:row=>{if(row.error)throw Error(row.error)}}}
  }
  globalThis.AudioWorkletNode=class{
    constructor(ctx,name,options){
      processor=new Processor(options)
      this.port={postMessage:data=>processor.port.onmessage({data:structuredClone(data)})}
    }
    connect(){}
  }
  async function render(rate,pause){
    globalThis.currentFrame=0
    globalThis.sampleRate=rate
    const m=new Mixer(config,{sound:true,volume:.76},'test',null,wasm)
    await m.graphLoad
    assert.deepEqual(m.errors,[])
    m.ctx={sampleRate,get currentTime(){return currentFrame/sampleRate},audioWorklet:{addModule:url=>import(url)}}
    const output={gain:{cancelScheduledValues(){},setTargetAtTime(){}}}
    m.master=m.duck=output
    m.bus=m.placed=Object.fromEntries(['music','ambient','effects','dialogue','ui'].map(id=>[id,output]))
    m.graphs.stream.bind(m.ctx,false)
    await m.graphs.stream.load
    assert.deepEqual(m.errors,[])
    const state=()=>JSON.parse(processor.bank.streamInspect())
    function block(){
      const outputs=Array.from({length:5},()=>[new Float32Array(128),new Float32Array(128)])
      assert(processor.process([],outputs))
      globalThis.currentFrame+=128
      return outputs[1][0]
    }
    m.scene('playing',0)
    m.play('wind',{instance:'outside'})
    for(let i=0;i<12;i++)block()
    assert(block().some(x=>Math.abs(x)>.001))
    assert.equal(state().active[0].instance,'outside')
    // Exercise both a future event already in Rust and one still in JS.
    m.graphs.play(null,{parameter:'speed',value:.5},m.ctx.currentTime+.008)
    block()
    m.graphs.play(null,{parameter:'speed',value:1},m.ctx.currentTime+.013)
    if(pause){
      const before=state()
      m.scene('paused',8)
      if(pause==='settings'){
        m.prefs.sound=false
        m.settings()
        m.prefs.sound=true
        m.settings()
      }
      for(let i=0;i<73;i++)assert(block().every(x=>x===0))
      assert.deepEqual(state(),before)
      m.scene('playing',8)
    }
    const samples=Array.from({length:20},block)
    assert.equal(processor.timing.device.discontinuities,0)
    assert.equal(processor.late,0)
    m.graphs.play(null,{stop:'outside'},m.ctx.currentTime+.002)
    for(let i=0;i<12;i++)block()
    assert.deepEqual(state().active,[])
    for(const [phase,tick,jump] of [['menu',0,false],['playing',0,false],['playing',8,true]]){
      m.scene('playing',0)
      m.play('wind',{instance:'outside'})
      block()
      assert.equal(state().active.length,1)
      m.scene('paused',8)
      if(jump)m.jump([],tick)
      m.scene(phase,tick)
      assert(block().every(x=>x===0))
      assert.deepEqual(state().active,[])
    }
    processor.port.onmessage({data:{dispose:true}})
    assert.equal(processor.process([],[]),false)
    return samples
  }
  // A sound behind a wall is muffled from its first sample, however soon it
  // starts, even when the worklet renders between two messages from the page.
  async function muffled(){
    globalThis.currentFrame=0
    globalThis.sampleRate=48000
    const nodes=[{id:'n',type:'noise',seed:3}]
    const m=new Mixer({
      graphs:{hiss:{duration:.05,gain:.3,fade:0,nodes},hum:{continuous:true,gain:.3,fade:.2,nodes}},
      graphMix:{spatial:{occlusion:{default:{transmission:.1,lowpass:800}}}}
    },{sound:true,volume:.76},'test',null,wasm)
    await m.graphLoad
    m.ctx={state:'running',sampleRate,get currentTime(){return currentFrame/sampleRate},audioWorklet:{addModule:url=>import(url)}}
    const output={gain:{cancelScheduledValues(){},setTargetAtTime(){}}}
    m.master=m.duck=output
    m.bus=m.placed=Object.fromEntries(['music','ambient','effects','dialogue','ui'].map(id=>[id,output]))
    m.graphs.stream.bind(m.ctx,false)
    await m.graphs.stream.load
    assert.deepEqual(m.errors,[])
    const post=m.graphs.stream.node.port.postMessage
    const heard={}
    function block(){
      const outputs=Array.from({length:10},()=>[new Float32Array(128),new Float32Array(128)])
      assert(processor.process([],outputs))
      globalThis.currentFrame+=128
      for(const v of JSON.parse(processor.bank.streamInspect()).active)(heard[v.voice]??=[]).push(v.obstruction[0])
      return outputs.flat().reduce((sum,lane)=>lane.reduce((e,x)=>e+x*x,sum),0)
    }
    m.graphs.stream.node.port.postMessage=data=>{post(data);if(!data.reset)block()}
    m.scene('playing',1)
    const at=[0,0,-3],obstruction=[.1,800,0,20000]
    // The probe names every positional start, and measures it by that name.
    const play=(tick,detail,voice,row)=>m.events([{id:voice,kind:'audio',tick,voice,detail:JSON.stringify({at,...detail})}],tick,
      row?[{voice,obstruction}]:[])
    const clip=()=>Array.from({length:40},block).reduce((a,b)=>a+b)
    play(1,{cue:'hiss'},'v0',false)
    const open=clip()
    // The least lead a batch keeps, once the page is about to fall behind.
    const near=()=>{m.graphs.anchor={tick:1,time:m.ctx.currentTime+.004}}
    near()
    play(1,{cue:'hiss'},'v1',true)
    const boxed=clip()
    assert(boxed>0&&open>10*boxed,`${boxed} of ${open} came through the wall`)
    near()
    play(1,{cue:'hum',instance:'h'},'v2',true)
    for(let i=0;i<40;i++)block()
    m.prefs.sound=false
    m.settings()
    m.prefs.sound=true
    near()
    const before=heard.v2.length
    m.settings()
    for(let i=0;i<40;i++)block()
    assert(heard.v2.length>before+20)
    // Started again in the open while its release still sounds behind the wall.
    // The release keeps its rows, and the next stop is for the new start.
    const stop=id=>m.events([{id,kind:'audio',tick:1,detail:'{"stop":"h"}'}],1)
    near()
    stop('s1')
    near()
    play(1,{cue:'hum',instance:'h',at:[4,0,0]},'v3',false)
    for(let i=0;i<8;i++)block()
    m.events([],1,[{voice:'v2',obstruction:[.05,800,0,20000]},{voice:'v3',obstruction:[1,20000,0,20000]}])
    for(let i=0;i<40;i++)block()
    const voices=()=>JSON.parse(processor.bank.streamInspect()).active
    assert.deepEqual(voices().map(v=>[v.voice,v.stop!=null]),[['v2',true],['v3',false]])
    assert(heard.v2.at(-1)<.08&&Math.min(...heard.v3)===1,`${heard.v2.at(-1)}, ${Math.min(...heard.v3)}`)
    near()
    stop('s2')
    for(let i=0;i<90;i++)block()
    assert.deepEqual(voices(),[])
    assert.equal(Math.min(...heard.v0),1)
    for(const name of ['v1','v2'])assert(Math.max(...heard[name])<.1001,`${name} opened at ${Math.max(...heard[name])}`)
    // The game goes from tick 200 back to 100. Its past makes no sound, the
    // wind blows as it did then, and a hiss at 105 is new again. The hiss at
    // 95 has another place in the whole list than when it came.
    const event=(tick,detail)=>({kind:'audio',tick,detail:JSON.stringify(detail)})
    const hiss={cue:'hiss',at},wind={cue:'hum',instance:'wind',at}
    const past=[event(20,wind),event(50,{...wind,instance:'rain'}),event(60,{stop:'rain'}),event(95,hiss)]
    const sum=n=>Array.from({length:n},block).reduce((a,b)=>a+b)
    for(const phase of ['playing','paused','menu']){
      m.scene('menu',0)
      m.scene('playing',1)
      m.events([past[3]],95)
      m.events([event(105,hiss)],105)
      m.events([event(150,{stop:'wind'}),event(150,{cue:'hum',instance:'snow'})],200)
      sum(375)
      m.scene(phase,phase==='menu'?0:200)
      sum(375)
      m.jump(past,100)
      m.scene('playing',100)
      sum(190)
      assert.deepEqual(m.inspect().sustained,['wind'],phase)
      assert.equal(voices().length,1,phase)
      m.jump([past[3]],100)
      sum(375)
      assert.equal(sum(40),0,`a sound of the past came back from ${phase}`)
      m.events([event(105,hiss)],105)
      assert(sum(75)>0,`the hiss at 105 stayed silent from ${phase}`)
      m.events([event(105,hiss)],105)
      assert.equal(sum(75),0,`the hiss at 105 sounded twice from ${phase}`)
    }
    processor.port.onmessage({data:{dispose:true}})
  }
  for(const rate of [48000,44100]){
    const reference=await render(rate,false)
    for(const pause of ['plain','settings'])assert.deepEqual(await render(rate,pause),reference)
  }
  await muffled()
  console.log('Audio graph pause, resume, stop, reset, jump and first obstruction passed')
}finally{
  rmSync(root,{force:true,recursive:true})
}
