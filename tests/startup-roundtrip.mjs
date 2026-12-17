// Compare trusted local exports of the same version before and after packing.
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {brotliDecompressSync,gunzipSync} from 'node:zlib'
import {unpack} from '../web/transfer.mjs'

const [original,release,out]=process.argv.slice(2)
if(!out)throw Error('node tests/startup-roundtrip.mjs ORIGINAL_EXPORT RELEASE_EXPORT OUTPUT.json')
const sha=data=>createHash('sha256').update(data).digest('hex')
function load(folder) {
  const root=path.resolve(folder)
  const doc=readFileSync(path.join(root,'manifest.json'))
  const m=JSON.parse(doc)
  assert.match(m.build,/^[0-9a-f]{20}$/)
  const app=path.join(root,'app-'+m.build)
  assert.ok(doc.equals(readFileSync(path.join(app,'manifest.json'))))
  const result={build:m.build,wire:m.wire,roster:m.counts,manifestSha256:sha(doc),raw:0,gzip:0,brotli:0,direct:[],bytes:0}
  const input=name=>{
    const full=path.resolve(app,name)
    assert.ok(full.startsWith(app+path.sep))
    return readFileSync(full)
  }
  for(const [name,row] of Object.entries(m.files)){
    const data=input(name)
    assert.equal(row.path,'app-'+m.build+'/'+name)
    assert.equal(data.length,row.bytes)
    assert.equal(sha(data),row.sha256)
    result.raw++
    result.bytes+=data.length
    const gzip=input(name+'.gz')
    assert.equal(gzip.length,row.transfer)
    assert.equal(sha(gzip),row.gzipSha256)
    assert.ok(gunzipSync(gzip).equals(data))
    result.gzip++
    if(row.brotli){
      const coded=input(name+'.br')
      assert.equal(coded.length,row.brotli.bytes)
      assert.equal(sha(coded),row.brotli.sha256)
      assert.ok(brotliDecompressSync(coded).equals(data))
      result.brotli++
      if(row.brotli.direct){
        assert.equal(row.brotli.direct,1)
        assert.ok(data.equals(unpack(coded,data.length)))
        result.direct.push(name)
      }
    }
  }
  const decoded=name=>m.files[name].brotli?.direct===1 ? unpack(input(name+'.br'),m.files[name].bytes) : input(name)
  return {input,decoded,m,app,result}
}
const a=load(original),b=load(release)
assert.equal(a.m.version,b.m.version)
assert.deepEqual(a.m.counts,b.m.counts)
assert.deepEqual(a.m.scene,b.m.scene)
assert.deepEqual(a.m.gameplay,b.m.gameplay)
assert.deepEqual(a.m.presentation,b.m.presentation)
assert.deepEqual(Object.keys(a.m.files),Object.keys(b.m.files).filter(k=>k!=='transfer.mjs'))
assert.ok(b.result.direct.includes('player_bg.wasm'))
let same=0,identicalBytes=0
for(const [key,row] of Object.entries(a.m.files)) {
  const next=b.m.files[key]
  assert.equal(row.startup,next.startup)
  if(['player_bg.wasm','runtime.mjs'].includes(key))continue
  assert.equal(row.sha256,next.sha256,key)
  assert.ok(a.input(key).equals(b.decoded(key)))
  same++
  identicalBytes+=row.bytes
}
async function replay(game){
  const {Game,initSync}=await import(pathToFileURL(path.join(game.app,'player.js')).href)
  initSync({module:game.decoded('player_bg.wasm')})
  const g=new Game(game.input('world.json').toString(),game.input('orders.psbc'))
  const trace=[]
  while(true){
    trace.push(g.digest())
    if(g.tick()>=180||g.advance(1)!==trace.length) break
  }
  const tick=trace.length-1
  const save=g.save()
  assert.equal(g.seek(0),0)
  assert.equal(g.digest(),trace[0])
  assert.equal(g.advance(tick),tick)
  assert.equal(g.digest(),trace[tick])
  g.restore(save)
  assert.equal(g.digest(),trace[tick])
  g.free()
  return {tick,trace,sha256:sha(JSON.stringify(trace)),save:sha(save)}
}
const before=await replay(a)
const after=await replay(b)
assert.deepEqual(before,after)
const record={previous:a.result,next:b.result,same,identicalBytes,...after}
writeFileSync(out,JSON.stringify(record,null,2)+'\n')
console.log(same,'unchanged files,',identicalBytes,'identical bytes;',after.tick,'ticks,',after.sha256)
