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
    for(const [phase,tick,seek] of [['menu',0,false],['playing',0,false],['playing',8,true]]){
      m.scene('playing',0)
      m.play('wind',{instance:'outside'})
      block()
      assert.equal(state().active.length,1)
      m.scene('paused',8)
      m.scene(phase,tick,seek)
      assert(block().every(x=>x===0))
      assert.deepEqual(state().active,[])
    }
    processor.port.onmessage({data:{dispose:true}})
    assert.equal(processor.process([],[]),false)
    return samples
  }
  for(const rate of [48000,44100]){
    const reference=await render(rate,false)
    for(const pause of ['plain','settings'])assert.deepEqual(await render(rate,pause),reference)
  }
  console.log('Audio graph pause, resume, stop and reset passed')
}finally{
  rmSync(root,{force:true,recursive:true})
}
