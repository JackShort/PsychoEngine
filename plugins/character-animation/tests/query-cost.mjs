// Optional arithmetic timing of this package's Wasm query alone. The typed
// input shim copies the same values as the qualified plugin.run route. No
// compilation, Wasmi metering, engine scheduling, game I/O or GPU time here.
import {readFile,writeFile} from 'node:fs/promises'
import {strict as assert} from 'node:assert'
import path from 'node:path'
const dir=path.resolve(process.argv[2])
const baseline=JSON.parse(await readFile(path.join(dir,'coverage.json')))
const data=JSON.parse(await readFile(path.join(dir,'inputs.json')))
const library=JSON.parse(await readFile(path.join(dir,'library.json')))
const root=new URL('../',import.meta.url)
const schema=JSON.parse(await readFile(new URL('plugin.json',root))).wasm.manifest.simulation
const bytes=await readFile(new URL('lib/character-animation.wasm',root))
function key(s) {
  let h=2166136261
  for(const x of new TextEncoder().encode(s))h=Math.imul(h^x,16777619)
  return h>>>0
}
const id=x=>x?key(x):0
const map=new Map
for(const entry of [...library.entities,...data]){
  for(const [type,fields] of Object.entries(entry.components)){
    const spec=schema.components[type].fields
    for(const [field,desc] of Object.entries(spec)){
      let value=fields[field]??desc.default
      if(value===undefined)continue
      const array=[value].flat(Infinity)
      if(desc.type==="entity")value=new Uint32Array(array.map(id))
      else if(desc.type==="u32")value=new Uint32Array(array)
      else value=new Uint32Array(new Float32Array(array).buffer)
      map.set([id(entry.id),key(type),key(field)].join('/'),value)
    }
  }
}
let words,actor,pointer
const output=key('state'),token=key('match')
const callbacks={
  frame:(address)=>{words[address>>>2]=1;return 1},
  get:(a,c,f,d,n)=>{
    const value=map.get([a>>>0,c>>>0,f>>>0].join('/'))
    const offset=d>>>2
    if(!value){words.fill(0,offset,offset+n);return 1}
    if(value.length!==n)throw Error('size mismatch')
    words.set(value,offset);return 1
  },
  param:(name,address,n)=>{words[address>>>2]=actor;return 1},
  result:(name,address,n)=>{if((name>>>0)===output)pointer=address;return 1}
}
const mod=await WebAssembly.compile(bytes)
const psy_v2={}
for(const {name} of WebAssembly.Module.imports(mod)){
  psy_v2[name]=callbacks[name]||(()=>{throw Error("unexpected query import "+name)})
}
const instance=await WebAssembly.instantiate(mod,{psy_v2})
words=new Uint32Array(instance.exports.memory.buffer)
const ids=data.map(r=>id(r.id))
function call(a) {
  actor=a
  if(instance.exports.step(token)!==0)throw Error('query failed')
}
for(const [i,a] of ids.entries()){
  call(a)
  const result=new Float32Array(words.buffer,pointer,24),expected=baseline.trials[i].advanced
  assert.equal(library.clips[result[0]],expected.clip)
  assert.equal(result[1],expected.frame)
}
for(let i=0;i<120;i++)for(const a of ids)call(a)
const samples=[]
for(let batch=0;batch<32;batch++){
  const start=performance.now()
  for(let i=0;i<32;i++)for(const a of ids)call(a)
  samples.push((performance.now()-start)*1000/(32*ids.length))
}
samples.sort((a,b)=>a-b)
const report={scope:'V8 Wasm match query including typed input copies, no Wasmi metering or engine scheduler',
  routeMatches:ids.length,iterations:32*32*ids.length,p50us:samples[16],p95us:samples[30],
  microseconds:samples,version:process.version}
await writeFile(path.join(dir,'query-cost.json'),JSON.stringify(report,null,2))
console.log('verified queries',ids.length,'warm microseconds',report.p50us,report.p95us)

