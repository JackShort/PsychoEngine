// Capture the published spatial record from the sealed Wasm player. No
// internal engine serialization or per-frame geometry export is required.
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {createHash} from 'node:crypto'
import assert from 'node:assert/strict'
const dir=path.resolve(process.argv[2])
const load=name=>JSON.parse(fs.readFileSync(path.join(dir,name+'.json')))
const hash=b=>createHash('sha256').update(b).digest('hex')
const author=load('author'),record=load('recording'),observations=load('samples')
const base=path.join(author.export,'app-'+author.build)
const read=name=>fs.readFileSync(path.join(base,name))
const {initSync,Game}=await import(pathToFileURL(path.join(base,'player.js')))
initSync({module:read('player_bg.wasm')})
const g=new Game(read('world.json').toString(),read('orders.psbc'))
g.reset(record.seed,record.seat)
for(const row of record.inputs)g.command(JSON.stringify(row))
const ticks=process.argv[3]?.split(',').map(Number)??observations.map(row=>row.tick)
assert(ticks.length&&ticks.every(t=>Number.isInteger(t)&&t>=1&&t<=record.ticks),'Frame outside take')
const source={package:'fluids',sdk:author.sdk,guest:author.guest,manifest:author.manifest,
    version:author.lock.version,release:author.lock.sha256,build:author.build,world:hash(read('world.json')),script:hash(read('orders.psbc')),
    recipe:hash(JSON.stringify(author.plan)),seed:record.seed,inputs:record.digest,
    takes:hash(JSON.stringify(record.inputs)),units:'metres / seconds',tickRate:60}
function grab(tick){
 if(g.tick()>tick)g.seek(tick)
 if(g.tick()<tick)g.advance(tick-g.tick())
 assert.equal(g.tick(),tick)
 const digest=g.digest()
 const reference=observations.find(s=>s.tick===tick)
 if(reference)assert.equal(digest,reference.digest)
 const packet=JSON.parse(g.ledger()).play.extensions.fluids.channels.field
 assert.equal(packet.tick,tick)
 const bytes=Buffer.from(packet.data,'base64')
 assert.equal(bytes.length,27136)
 return {tick,seconds:tick/60,digest,sha256:hash(bytes),data:packet.data}
}
const frames=ticks.map(grab)
for(const i of [ticks.length-1,0,Math.floor(ticks.length/2)]){
 assert.deepEqual(grab(ticks[i]),frames[i],'Replaying a random frame changed the spatial record')
}
const cache={format:'outer.fluids.spatial',version:1,source,warmupTicks:Math.min(...ticks)-1,
      layout:{layers:2,bytesPerLayer:13568,header:16,cells:320,parcels:96,vector:'vec4f-le'},
      lighting:'Relit at playback. Camera and light independent.',frames}
fs.writeFileSync(path.join(dir,'spatial.json'),JSON.stringify(cache))
console.log('Baked',frames.length,'frames from',Math.min(...ticks),'to',Math.max(...ticks))
