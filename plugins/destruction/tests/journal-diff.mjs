// Guest-only differential oracle for event queries and cosmetic processing.
// Pass a previous release folder and the new simulation Wasm. This reproduces
// a small part of the public ABI and does not qualify a host, fuel or timing.
import {readFile,writeFile} from "node:fs/promises"
import {join} from "node:path"
import {createHash} from "node:crypto"
import assert from "node:assert/strict"

const [, , previous, next, output]=process.argv
const ref=JSON.parse(await readFile(join(previous,"plugin.json"),"utf8"))
const schema=ref.wasm.manifest.simulation
const binaries=await Promise.all([join(previous,ref.wasm.entry),next].map(p=>readFile(p)))
const modules=binaries.map(b=>new WebAssembly.Module(b))
const digest=b=>createHash("sha256").update(b).digest("hex")
const key=s=>Buffer.from(s).reduce((k,c)=>Math.imul(k^c,16777619)>>>0,2166136261)
const types=["","f32","i32","u32","bool","vec2","vec3","vec4","quat","entity"]
const bits=x=>new Uint32Array(Float32Array.of(x).buffer)[0]
const array=(n,f)=>Array.from({length:n},(_,i)=>f(i))
const T=51371249
const cid="Collection", effect="Debris", ring="History", tail="ContactTail", policy="FragmentPolicy"
const tables=[ring,tail,effect,policy]
const configs=new Map()
const spec=(c,f)=>configs.get((c>>>0)+":"+(f>>>0))
for(const c of tables){
  const {fields}=schema.components[c]
  for(const [f,v] of Object.entries(fields)){
    const tag=types.indexOf(v.type), size=({vec2:2,vec3:3,vec4:4})[v.type]||1
    const count=v.count||1
    assert(tag>0,JSON.stringify(v))
    const id=key(c)+":"+key(f)
    const init=Array.isArray(v.default)?v.default.flat():Array(size*count).fill(v.default??0)
    assert.equal(init.length,size*count)
    assert(!configs.has(id))
    configs.set(id,{id,name:c+"."+f,component:c,field:f,count,size,tag,
                    init:Uint32Array.from(init,size===1&&tag!==1?Number:bits)})
  }
}
const history=spec(key(ring),key("kind")).count
const extra=spec(key(tail),key("part")).count
function inputs({ordinary,appendix,after,discard,overrides}){
  const regular=ordinary+after, seq=regular+appendix
  const lost=Math.max(discard||0,seq-history-(after>=history?0:appendix))
  const out=new Map()
  for(const r of configs.values())out.set(r.id,r.init.slice())
  const assign=(c,obj)=>{
    for(const [k,val] of Object.entries(obj)){
      const {id,size,tag,count}=spec(key(c),key(k))
      const dst=out.get(id)
      const f=size===1&&tag!==1?Number:bits
      if(typeof val==="function"){
        for(let i=0;i<count;i++){
          const row=val(i)
          if(row!==undefined)dst.set([row].flat().map(f),i*size)
        }
      }else dst.set([val].flat().map(f))
    }
  }
  // Include nonzero values in unused cells to detect silent prefix erasure.
  assign(ring,{
    sequence:seq,regular,lost,extraFrom:ordinary,extraTo:ordinary+appendix,
    tick:i=>41+i%21,kind:i=>[1,2,4,6,5,12,11][i%7],part:i=>71+i,
    material:i=>i%13===12?799:37,bond:i=>i%3===0?0:101+i,cause:i=>i+777,
    point:i=>[i*.42,(i+3)/4,-i/8],input:i=>i/50,applied:i=>i/42
  })
  assign(tail,{
    tick:40,part:i=>i+123,cause:i=>901+i,material:i=>37,
    input:i=>i/91,x:i=>.11*i,y:i=>20-i/100,z:i=>4+i/80,
  })
  const sentinel=i=>i<Math.min(regular,history)?0:3027+i
  assign(effect,{
    revision:1,materials:[37],styles:[.6,.3,.2,1],finish:[1,.7,.3,1],counts:[20],
    cues:4,capacity:160,launch:[2,4,-1,1],floor:.1,cleanup:[4,.4,2,0],
    generation:sentinel,admitted:i=>sentinel(i)%13,reason:i=>sentinel(i)%3,
    lastChange:sentinel,drift:i=>[sentinel(i)*.01,1,0],
  })
  if(overrides)assign(policy,{length:3,keys:[71,102,108],styles:[2,1,3],counts:[12,1,7]})
  return {out,seq,lost}
}
function compile(module){
  let memory, current, results, params, traffic, tick
  const dst=(ptr,words)=>new Uint32Array(memory.buffer,ptr,words)
  const env={
    frame(ptr){dst(ptr,5).set([tick,bits(1/60),0,bits(-9.81),0])},
    members(comp,ptr,size,start){
      assert([key(cid),key(effect)].includes(comp>>>0))
      if((comp>>>0)!==key(effect)||start>0||!size)return 0
      dst(ptr,1)[0]=T
      return 1
    },
    get(id,c,f,ptr,n){
      assert.equal(id,T)
      const cfg=spec(c,f)
      assert(cfg,"Unexpected component read")
      const b=current.get(cfg.id)
      assert.equal(b.length,n,cfg.name)
      dst(ptr,n).set(b)
      traffic.read+=n*4
      return 1
    },
    get_range(id,c,f,ptr,packed){
      assert.equal(id,T)
      const r=spec(c,f), tag=packed>>>24, start=packed>>>12&4095, count=packed&4095
      assert.equal(r.tag,tag,r.name)
      assert(start+count<=r.count,r.name)
      const b=current.get(r.id).subarray(start*r.size,(start+count)*r.size)
      dst(ptr,b.length).set(b)
      traffic.read+=b.length*4
      traffic.ranges++
      return 1
    },
    set(id,c,f,ptr,n){
      assert.equal(id,T)
      const r=spec(c,f)
      assert(r,"Unexpected component write")
      assert.equal(r.count*r.size,n)
      const b=dst(ptr,n)
      current.set(r.id,b.slice())
      results[r.name]=b.slice()
      traffic.write+=n*4
    },
    result(k,p,n){results["out"+(k>>>0)]=dst(p,n).slice()},
    param(k,p,n){
      const input=params.get(k>>>0)
      if(input)dst(p,n).set(input)
      else dst(p,n).fill(0)
    },
    publish(k,p,n){
      results["channel"+(k>>>0)]=dst(p,n/4).slice()
      traffic.channel+=n
    }
  }
  const imports={...env}
  for(const {module:space,name} of WebAssembly.Module.imports(module)){
    assert.equal(space,"psy_v2")
    imports[name]??=()=>{throw Error("Unexpected SDK call "+name)}
  }
  const {exports}=new WebAssembly.Instance(module,{psy_v2:imports})
  memory=exports.memory
  return {
    reset(source){ current=new Map(source) },
    invoke(method,input={},t=70){
      tick=t
      params=new Map(Object.entries({target:T,...input}).map(([k,v])=>[key(k),[v].flat()]))
      results={}
      traffic={read:0,write:0,channel:0,ranges:0}
      assert.equal(exports.step(method==="publish"?2:key(method)),0,method)
      return {results,traffic}
    }
  }
}
const pair=modules.map(compile)
const cases=[]
for(const overrides of [true,false])
for(const initial of [0,1,2,15,16,17,history-1,history,history+1,history*3+31,0xffffffff])
 for(const appendix of [0,1,31,32,extra])
  for(const after of [0,1,5,32,history-1,history,history+1]){
    // Also test a real head at UINT32_MAX, not only a forward cursor.
    const ordinary=initial===0xffffffff ? initial-appendix-after : initial
    if(!ordinary&&appendix)continue
    if(!appendix&&after>0)continue
    const args={ordinary,appendix,after,overrides}
    if(ordinary>history&&appendix===1)args.discard=ordinary-4
    const {out,seq,lost}=inputs(args)
    for(const instance of pair)instance.reset(out)
    const checks={}
    const compare=(k,method,params,t)=>{
      const [a,b]=pair.map(x=>x.invoke(method,params,t))
      assert.deepEqual(b.results,a.results,JSON.stringify({args,k,params}))
      const v=checks[k]??={calls:0,before:0,after:0,write:0,channel:0,ranges:0}
      v.calls++;v.before+=a.traffic.read;v.after+=b.traffic.read
      v.write+=b.traffic.write;v.channel+=b.traffic.channel;v.ranges+=b.traffic.ranges
      assert.equal(a.traffic.write,b.traffic.write)
      assert.equal(a.traffic.channel,b.traffic.channel)
      return b.results
    }
    compare("activation","publish",{},70)
    for(let t=71;t<=73;t++)compare("active","publish",{},t)
    const boundaries=[0,lost,seq,ordinary,ordinary+appendix,history,history*2,extra]
    for(const seq of new Set(boundaries.flatMap(n=>[n,n-1,n+1,n-31,n-32,0xffffffff]).filter(n=>n>=0&&n<=0xffffffff))){
       compare("event","event",{sequence:seq})
       compare("page","events",{after:seq})
       compare("landings","landings",{sequence:seq,wind:bits(3)})
    }
    compare("reclaim","retire",{revision:1,request:1,through:seq,material:overrides?37:0},74)
    compare("cleanup","publish",{},75)
    compare("dormant","publish",{},600)
    compare("expired","publish",{},601)
    cases.push({...args,checks})
  }
let calls=0
for(const c of cases)for(const v of Object.values(c.checks))calls+=v.calls
console.log(cases.length,"tables",calls,"matching calls")
console.log(cases[1])
if(output)await writeFile(output,JSON.stringify({modules:binaries.map(digest),cases,calls},null,2)+"\n")
