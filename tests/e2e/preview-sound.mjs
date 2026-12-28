// Use the sealed tests/plugins/audio.py take (one bell on tick 3, offset 120).
// The stand-alone noise source isolates scheduling from the project's assets.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {join,resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

export async function previewSound(directory) {
  const app=resolve(directory)
  const {Game,SoundPlayer,initSync}=await import(pathToFileURL(join(app,'player.js')))
  initSync({module:readFileSync(join(app,'player_bg.wasm'))})
  const source=readFileSync(join(app,'world.json'),'utf8')
  const code=readFileSync(join(app,'orders.venom'))
  const game=()=>new Game(source,code)
  const nodes=[{type:'noise',id:'n',seed:12}]
  const caption={en:'A signal',de:'Ein Signal'}
  const base={
    reverb:0,
    cues:{bell:{graph:'signal',caption,captionMs:100}},
    graphs:{signal:{duration:.22,gain:.5,nodes}},
    graphMix:{spatial:{occlusion:{default:{transmission:.12,lowpass:810}}}}
  }
  const lens=JSON.stringify({eye:[-2,1,0],target:[2,1,0]})
  const capture=clip=>{
    const player=new SoundPlayer(JSON.stringify({base,clip}))
    const g=game(),packets=[]
    try {
      player.begin()
      assert.throws(()=>player.render(128))
      const status=()=>JSON.parse(player.control('{"op":"clip"}'))
      let step=status()
      if(step.baseTick)g.advance(step.baseTick)
      while(!step.complete){
        if(step.advance)g.advance(1)
        const before=g.digest()
        packets.push(player.recordGame(g,lens))
        assert.equal(g.digest(),before,'recording mutated the simulation')
        step=status()
      }
      assert.throws(()=>player.recordGame(g,lens))
      const r=JSON.parse(player.inspect()).clip,bytes=Buffer.concat(packets)
      assert.equal(r.samples,clip.samples)
      assert.equal(bytes.length,4*clip.samples)
      assert.equal(r.rate,48000)
      assert.equal(r.bits,16)
      assert.equal(r.channels,2)
      assert.equal(r.clipped,0)
      return {r,bytes}
    } finally {g.free();player.free()}
  }
  for(const clip of [{tick:0,samples:0},{tick:0,samples:28800001},{tick:5,samples:8,recordingTicks:4}]){
    assert.throws(()=>new SoundPlayer(JSON.stringify({base,clip})))
  }
  const full=capture({tick:0,samples:6401})
  const middle=capture({tick:2,samples:4801})
  assert.equal(full.r.voices,1)
  assert.equal(full.r.maxDriftSamples,0)
  assert.equal(full.r.listenerCount,10)
  assert.equal(middle.r.prerollTicks,2)
  assert.equal(middle.r.offset,1600)
  assert(full.r.acoustics>0)
  assert(full.r.peak>0)
  const onset=Math.floor(full.bytes.findIndex(x=>x!==0)/4)
  assert(onset>=2520&&onset<2560,'unexpected cue onset '+onset)
  assert.deepEqual(middle.bytes,full.bytes.subarray(6400))
  const tail=capture({tick:1,samples:17003,recordingTicks:2})
  assert.equal(tail.r.listenerCount,3)
  assert.equal(tail.r.peak,0)
  assert.equal(capture({tick:0,samples:1}).r.listenerCount,2)
  const g=game()
  try {
    const config=JSON.stringify({base})
    assert.equal(JSON.parse(g.captureCaption(config)),'')
    for(let tick=1;tick<=10;tick++){
      g.advance(1)
      const before=g.digest()
      assert.deepEqual(JSON.parse(g.captureCaption('')),tick>=3&&tick<9?caption:'')
      assert.equal(g.digest(),before)
    }
    g.seek(0)
    assert.equal(JSON.parse(g.captureCaption(config)),'')
    g.advance(3)
    assert.deepEqual(JSON.parse(g.captureCaption('')),caption)
  } finally {g.free()}
  return {onset,frames:full.r.samples,paths:full.r.acoustics}
}
if(process.argv[1]&&pathToFileURL(resolve(process.argv[1])).href===import.meta.url){
  console.log('Preview capture and captions passed',await previewSound(process.argv[2]))
}
