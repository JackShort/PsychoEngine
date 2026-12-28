// Check native scheduling and temporary sources on a real compiled export.
// Run after building target/client with node tests/e2e/live-audition.mjs.
import assert from 'node:assert/strict'
import {openPlayer,play,send} from '../runtime/sound-player.mjs'

const {SoundPlayer}=await openPlayer(process.argv[2])
const empty=new Uint8Array()
const audition=(m,data,bytes=empty)=>JSON.parse(m.audition(JSON.stringify(data),bytes))
function wav(n,value,rate=24000){
  const b=Buffer.alloc(44+n*2)
  b.write('RIFF');b.writeUInt32LE(b.length-8,4);b.write('WAVEfmt ',8)
  b.writeUInt32LE(16,16);b.writeUInt16LE(1,20);b.writeUInt16LE(1,22);b.writeUInt32LE(rate,24)
  b.writeUInt32LE(rate*2,28);b.writeUInt16LE(2,32);b.writeUInt16LE(16,34)
  b.write('data',36);b.writeUInt32LE(n*2,40)
  for(let i=0;i<n;i++)b.writeInt16LE(value,44+i*2)
  return b
}
const taps=['master','music','ambient','effects','dialogue','ui']
const definition={continuous:true,bus:'ambient',gain:.25,nodes:[{id:'source',type:'noise',seed:2}]}
const params={speed:{default:.25,min:0,max:1,smoothMs:20}}
const base={reverb:0,parameters:params,graphs:{wind:definition},cues:{
  record:{file:'test',bus:'effects'},mirror:{file:'test',bus:'ui'},air:{graph:'wind'}
}}
const candidate={kind:'wav',preview:'aud_'+ 'd'.repeat(32),cue:'record',asset:'replacement',pcm:{frames:1200,sampleRate:24000,channels:1}}
const graphCandidate={kind:'graph',preview:'aud_'+'a'.repeat(32),cue:'air',graph:'guest'}
const install=(m,meta,bytes,extra={})=>audition(m,{op:'preview',attachment:'a',candidate:{...meta,bytes:bytes.length},...extra},bytes)
const restore=(m,meta,attachment='a')=>audition(m,{op:'restore',attachment,preview:meta.preview})
const schedule=(m,events,extra={})=>audition(m,{op:'schedule',events,start:11037,device:9000,now:9000,queued:512,frames:12000,...extra})
const render=(m,n,packet=307)=>{
  const all=new Float32Array(n*12)
  for(let i=0;i<n;i+=packet){
    const frames=Math.min(packet,n-i)
    const data=m.renderTap(frames)
    assert.equal(data.length,frames*12)
    all.set(data,i*12)
  }
  assert.ok(all.every(Number.isFinite))
  return all
}
const channel=(pcm,bus,side=0)=>pcm.filter((_,i)=>i%12===taps.indexOf(bus)*2+side)
const peak=pcm=>pcm.reduce((max,x)=>Math.max(max,Math.abs(x)),0)
const inspect=m=>JSON.parse(m.inspect())
for(const rate of [44100,48000]){
  const device=()=>{
    const m=new SoundPlayer(JSON.stringify({base,rate,prefs:{sound:true,volume:.8}}))
    m.bind('test',wav(1200,3200))
    play(m,11)
    return m
  }
  const m=device(),other=device()
  try{
    assert.deepEqual(inspect(m).tapBuses,taps)
    const rejected=schedule(m,[{cue:'record'}],{start:9200})
    assert.match(rejected.unavailable,/lead/)
    assert.throws(()=>schedule(m,[{cue:'record'},{cue:'unknown'}]),/Unknown cue/)
    assert.throws(()=>schedule(m,[{cue:'air'}]),/stable instance/)
    assert.throws(()=>schedule(m,[{parameter:'speed',value:3}]),/parameter/)
    assert.throws(()=>schedule(m,[{cue:'air',repeat:2,instance:'bad'}]),/Repeat/)
    const bytes=wav(1200,-4800)
    assert.throws(()=>install(m,candidate,wav(1000,-4800)),/clock mismatch/)
    assert.equal(inspect(m).preview,undefined)
    const p=install(m,candidate,bytes)
    assert.equal(p.prior,'test');assert.equal(p.decodedFrames,1200)
    assert.equal(p.rate,24000)
    assert.throws(()=>install(m,candidate,bytes),/active audition/)
    assert.throws(()=>restore(m,candidate,'b'),/does not own/)
    assert.equal(audition(m,{op:'detach',attachment:'b'}),null)
    assert.throws(()=>restore(m,{...candidate,preview:'changed'}),/ID has changed/)
    assert.equal(inspect(m).preview.preview,candidate.preview)
    const a=schedule(m,[{cue:'record',offset:29,repeat:2},{cue:'mirror',offset:33}])
    assert.deepEqual(a.scheduled.map(r=>r.offset),[29,33,29+rate/20])
    for(const row of a.scheduled) {
      assert.ok(row.accepted)
      assert.equal(row.sample,11037+row.offset)
      assert.equal(row.sample,row.scheduledSample)
    }
    const count=8192
    const packet=render(m,count)
    const dry=channel(packet,'effects'),ui=channel(packet,'ui')
    assert.equal(dry.findIndex(x=>x!==0),11037+29-9512)
    assert.equal(ui.findIndex(x=>x!==0),11037+33-9512)
    assert.ok(dry[1650]<0&&ui[1650]>0)
    assert.equal(peak(channel(packet,'music')),0)
    assert.ok(peak(channel(packet,'master'))>.001)
    assert.equal(restore(m,candidate).preview,candidate.preview)
    send(m,{op:'play',cue:'record',event:{}})
    assert.ok(channel(render(m,4096),'effects')[300]>0)
    // A candidate and its live starts go through the same bank as real controls.
    const bank={parameters:params,graphs:{guest:{...definition,bus:'dialogue'}},cues:{air:{graph:'guest'}}}
    const raw=Buffer.from(JSON.stringify(bank))
    const g=install(m,graphCandidate,raw,{bank})
    assert.equal(g.prior,'wind');assert.equal(g.continuous,true)
    send(m,{op:'state',tick:12,state:{camera:{eye:[0,0,0],target:[0,0,-1]}},events:[{kind:'audio',tick:12,id:'step',detail:'{"cue":"air","instance":"dev"}'}]})
    const live=render(m,8192)
    assert.ok(peak(channel(live,'dialogue'))>0)
    assert.equal(peak(channel(live,'ambient')),0)
    const controls=schedule(m,[{parameter:'speed',value:.3},{stop:'dev',offset:21}])
    assert.equal(controls.scheduled.length,2)
    render(m,8192)
    assert.equal(audition(m,{op:'detach',attachment:'a'}).preview,g.preview)
    const sample={duration:.024,bus:'effects',nodes:[{id:'take',type:'sample',file:'take',start:0,end:960}]}
    const sampled={graphs:{guest:sample},cues:{air:{graph:'guest'}}}
    const file=wav(1500,-1600,48000)
    const meta=install(m,graphCandidate,file,{bank:sampled,files:[{file:'take',offset:0,bytes:file.length}]})
    assert.equal(meta.continuous,false)
    assert.ok(schedule(m,[{cue:'air',offset:335}]).scheduled[0].accepted)
    assert.ok(peak(channel(render(m,8192),'effects'))>0)
    restore(m,graphCandidate)
    send(m,{op:'play',cue:'air',event:{instance:'orig'}})
    assert.ok(peak(channel(render(m,8192),'ambient'))>0)
    send(m,{op:'scene',phase:'paused',tick:12})
    assert.equal(peak(render(m,17)),0)
    send(m,{op:'scene',phase:'playing',tick:12})
    assert.ok(peak(render(m,1024))>0)
    // The optional meter path must not alter or re-render the master.
    const standard=device()
    try{
      for(const player of [other,standard])schedule(player,[{cue:'record',offset:47}])
      const output=render(other,count,31), stereo=standard.render(count)
      for(let i=0;i<2;i++)assert.deepEqual(channel(output,'master',i),stereo.filter((_,n)=>n%2===i))
    }finally{standard.free()}
    console.log('Live audition, device taps and schedule passed at',rate,'Hz')
  }finally{m.free();other.free()}
}

// A development command may arrive before any full packet is consumed, or
// immediately after a hold with only part of the head packet left. The
// device reports the hardware time when the entire packet is accepted.
let Device
globalThis.registerProcessor=(_,klass)=>{Device=klass}
globalThis.AudioWorkletProcessor=class{constructor(){this.port={}}}
await import('../../web/audio-worklet.mjs')
const output=new Device(),seen=[],line={postMessage:p=>seen.push(p)}
output.port.onmessage({data:{line}})
const command=data=>line.onmessage({data})
command({reset:7})
const pcm=Float32Array.from({length:512*12},(_,i)=>i+1)
command({pcm})
const quantum=(at,n,offset)=>{
  globalThis.currentFrame=at
  const outputs=taps.map(()=>[new Float32Array(n),new Float32Array(n)])
  assert.equal(output.process([],outputs),true)
  for(let b=0;b<taps.length;b++)for(let side=0;side<2;side++)for(let j=0;j<n;j++)
    assert.equal(outputs[b][side][j],offset===null?0:pcm[12*(offset+j)+2*b+side])
}
quantum(1000,128,0)
assert.deepEqual(seen,[])
command({hold:true})
quantum(1128,128,null)
command({hold:false})
quantum(2064,129,128)
assert.deepEqual(seen,[])
quantum(2193,255,257)
assert.deepEqual(seen.at(-1),{generation:7,sample:2448,accepted:512})
console.log('Device acknowledges completed packets across clock gaps and resume')
