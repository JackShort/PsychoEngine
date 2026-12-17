// Standalone WebAssembly parity check. Re-instantiate for every invocation
// so no scratch word or unrelated global can survive the documented ABI.
import fs from "node:fs"
import path from "node:path"
import assert from "node:assert/strict"

const root=process.argv[2]
const read=file=>fs.readFileSync(path.resolve(root,file))
const manifest=JSON.parse(fs.readFileSync(new URL("../manifest.json",import.meta.url)))
const module=new WebAssembly.Module(read("guest.wasm"))
const imports=WebAssembly.Module.imports(module)
assert.deepEqual(imports.map(x=>x.module+"."+x.name).sort(),[...manifest.imports].sort())
function key(s){
  let k=2166136261
  for(const b of Buffer.from(s))k=Math.imul(k^b,16777619)
  return k>>>0
}
const f=v=>new Uint32Array(Float32Array.of(v).buffer)[0]
const host=(config,previous=null)=>{
  let checkpoint,packet,extra,veils,lamps,display,sight
  const step=(tick,method=null,inputs={},expected=0)=>{
    if(!method){lamps=undefined;display=undefined;sight=undefined}
    let bytes,words
    const results={}
    const fields=manifest.simulation.methods[method]
    const map=(t,x)=>t==="u32"||t==="bool"||t==="entity"?x>>>0:f(x)
    const id=(dictionary,k)=>Object.keys(dictionary).find(x=>key(x)===(k>>>0))
    const api={
      config:(ptr,max)=>{
        if(max){assert(max>=config.length);bytes.set(config,ptr)}
        return config.length
      },
      previous_config:(ptr,max)=>{
        if(!previous||method!=="reconfigure")return 0
        if(max){assert(max>=previous.length);bytes.set(previous,ptr)}
        return previous.length
      },
      frame:(ptr)=>{words.set([tick,f(1/60),0,f(-9.81),0],ptr/4);return 1},
      param:(k,ptr,n)=>{
        const name=id(fields.params,k)
        assert(name)
        const {type}=fields.params[name]
        const v=inputs[name]??new Array(n).fill(0)
        const a=[v].flat().map(x=>map(type,x))
        assert.equal(a.length,n)
        words.set(a,ptr/4)
        return n
      },
      result:(k,ptr,n)=>{
        const name=id(fields.results,k)
        assert(name)
        assert(!(name in results))
        const t=fields.results[name].type
        const view=["u32","bool","entity"].includes(t)?words:new Float32Array(bytes.buffer)
        results[name]=n===1?view[ptr/4]:Array.from(view.slice(ptr/4,ptr/4+n))
        return n
      },
      publish:(k,ptr,n)=>{
        const channel=id(manifest.simulation.channels,k)
        assert(channel&&n<=manifest.simulation.channels[channel].maxBytes)
        const data=Buffer.from(bytes.slice(ptr,ptr+n))
        if(channel==="particles")packet=data
        else if(channel==="extras")extra=data
        else if(channel==="veils")veils=data
        else if(channel==="lamps"){assert.equal(lamps,undefined);lamps=data}
        else if(channel==="display"){assert.equal(display,undefined);display=data}
        else if(channel==="sight"){assert.equal(sight,undefined);sight=data}
        else throw Error(channel)
        return n
      }
    }

    for(const {name} of imports){
      if(!api[name])api[name]=()=>{throw Error("unexpected "+name)}
    }
    const instance=new WebAssembly.Instance(module,{psy_v2:api}).exports
    bytes=new Uint8Array(instance.memory.buffer)
    words=new Uint32Array(bytes.buffer)
    assert(bytes.length<=manifest.limits.memoryPages*65536)
    const ptr=instance.state_ptr(),sz=manifest.simulation.stateBytes
    assert(ptr+sz<=bytes.length)
    if(checkpoint)bytes.set(checkpoint,ptr)
    const code=instance.step(method?key(method):2)
    assert.equal(code,expected)
    if(code!==0)return
    if(!method)assert(lamps&&(!config.length||(display&&sight)),"missing lamp, display or sight publication")
    if(fields?.mode!=="query")checkpoint=Buffer.from(bytes.slice(ptr,ptr+sz))
    return results
  }
  return {step,get packet(){return packet},get extra(){return extra},get veils(){return veils},get checkpoint(){return checkpoint},
    get lamps(){return lamps},
    get display(){return display},
    get sight(){return sight},
    restore(v){checkpoint=Buffer.from(v)}}
}
const unbound=host(Buffer.alloc(0))
unbound.step(1)
assert.equal(unbound.lamps.length,0)
assert.equal(unbound.display,undefined)
if(process.argv[3]) (await import("./native-lights.mjs")).verify(process.argv[3],host,key)
if(process.argv[3]) (await import("./transition.mjs")).verify(process.argv[3],host,key)
if(process.argv[3]) (await import("./visibility.mjs")).verify(process.argv[3],host)
if(process.argv[3]) (await import("./birth.mjs")).verify(process.argv[3],host,key)
if(process.argv[3]) (await import("./response.mjs")).verify(process.argv[3],host,key)
// Wrong size or plan magic must fail before publication or a state commit.
const invalid=read("falls-384.plan")
invalid[0]^=1
for(const config of [invalid,invalid.subarray(0,invalid.length-4)]){
  const bad=host(config)
  bad.step(1,null,{},11)
  assert.equal(bad.packet,undefined)
  assert.equal(bad.checkpoint,undefined)
}
for (const cap of [384,64]){
  const fixture="falls-"+cap
  const player=host(read(fixture+".plan"))
  const s=player.step
  const {handle,status}=s(1,"play",{request:1})
  assert.equal(status,1);assert.equal(handle,257)
  assert.equal(s(1,"set",{handle,param:key("flow"),value:[2,0,0,0]}).status,1)
  let snapshot
  for(let tick=1;tick<=240;tick++){
    s(tick)
    assert.equal(player.lamps.length,0)
    if([1,42,60,80,90,120,180,240].includes(tick)){
      assert(player.packet.equals(read(fixture+"-"+tick+".channel")),"channel "+tick)
      if(player.extra)assert.equal(player.extra.length*4,player.packet.length)
    }
    if(tick===80||tick===240){
      assert(player.checkpoint.equals(read(fixture+"-"+tick+".state")),"state "+tick)
      if(tick===80)snapshot=player.checkpoint
    }
  }
  const final=player.checkpoint
  const report=s(240,"stats",{emitter:key("spray")})
  assert.equal(report.live,Math.min(288,cap))
  const saved=player.packet
  player.restore(snapshot)
  for(let t=81;t<=240;t++)s(t)
  assert(final.equals(player.checkpoint))
  assert(saved.equals(player.packet))
  const same=player.checkpoint
  s(240)
  assert(same.equals(player.checkpoint))
  console.log(JSON.stringify({cap,stateBytes:final.length,packets:8,replay:true,live:report.live,dropped:report.dropped}))
}

