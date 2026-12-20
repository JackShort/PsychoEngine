// Compare the real submitted rows and pixels through the sealed player.
import {createHash} from "node:crypto"
import {readFile,writeFile,mkdir} from "node:fs/promises"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {createRequire} from "node:module"
import assert from "node:assert/strict"
const {fixture}=await import(pathToFileURL(join(process.env.VFX_SDK,"tests/runtime/harness.mjs")))
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?join(process.env.NODE_LIB,"pngjs"):"pngjs")
const [folder,profile]=process.argv.slice(2)
assert(["compact","standard"].includes(profile))
const root=resolve(folder),out=join(root,"captures-"+profile)
await mkdir(out)
const read=async file=>JSON.parse(await readFile(file))
const hash=data=>createHash("sha256").update(data).digest("hex")
const prior=await read(join(root,"previous/native.json"))
const width=896,height=504
const report={profile,width,height,views:{}}
const save=()=>writeFile(join(out,"result.json"),JSON.stringify(report,null,2)+"\n")
const distance=(a,b)=>Math.hypot(...a.map((v,i)=>v-b[i]))
const difference=async(a,b)=>{
  const raw=async name=>PNG.sync.read(await readFile(join(out,name+".png"))).data
  const x=await raw(a),y=await raw(b)
  assert.equal(x.length,y.length)
  let changed=0,total=0
  for(let i=0;i<x.length;i+=4){
    const k=Math.max(...[0,1,2].map(j=>Math.abs(x[i+j]-y[i+j])))
    if(k>=8)changed++
    total+=k
  }
  return {changed,meanPeak:total/(x.length/4)}
}

for(const mode of ["previous","default","world","instance","animated"]){
  const path=join(root,mode),game=await read(join(path,"native.json"))
  const rig=mode==="animated"
  if(!rig&&mode!=="instance"){
    assert.deepEqual(game.samples,prior.samples)
    assert.equal(game.compiled,prior.compiled)
    if(mode==="default")assert.equal(game.source,prior.source)
  }
  assert.equal(game.playerSha256,prior.playerSha256)
  assert.equal(hash(await readFile(join(game.export,game.client,"player_bg.wasm"))),prior.playerSha256)
  const stats=report.views[mode]={build:game.build,release:game.release,frames:[]}
  const targets=rig?[13,45,80]:[25,71,91,111]
  const samples=rig?await read(join(path,"captures.json")):game.samples
  const sequence=rig?[7,13,14,45,46,80,81]:[1,2,25,26,71,72,91,92,111,112,121]
  const cam=rig?{eye:[.35,1.24,2.85],target:[.15,1.18,0],fov:44}:
      {eye:[0,0,4.74],target:[0,0,0],fov:46}
  stats.camera=cam
  await fixture(async page=>{
    report.browser=page.context().browser().version()
    const result=await page.evaluate(async({seed,cam})=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      g.reset(seed,0)
      globalThis.stepTo=t=>{
        while(g.tick()<t){
          const before=g.tick()
          g.advance(Math.min(6,t-g.tick()))
          if(g.tick()<=before)throw Error("Game stopped at "+g.tick())
        }
        if(g.tick()!==t)throw Error("Overshoot")
        return g.digest()
      }
      globalThis.measure=async ()=>{
        const t=g.tick(),before=g.digest()
        await draw({...cam,seconds:t/60,alpha:1,cut:true,clearGi:true,jitter:false,exposure:1})
        const counters=await r.extensionData("vfx","counters",0,0,384,1)
        const [tick,frame,live]=new Uint32Array(counters.buffer,counters.byteOffset,96)
        if(tick!==t||frame!==r.frame_number()||before!==g.digest())throw Error("Readback drift")
        const rows=[],payload=new Uint8Array(64*live)
        for(let i=0;i<live;i+=96){
          const n=Math.min(96,live-i)
          const raw=await r.extensionData("vfx","particles",i*64,0,n*64,1)
          payload.set(raw,i*64)
          const u=new Uint32Array(raw.buffer,raw.byteOffset,n*16)
          const f=new Float32Array(raw.buffer,raw.byteOffset,n*16)
          for(let j=0;j<n*16;j+=16)rows.push({
            emitter:u[j+14]>>>16&255,slot:u[j+14]>>>24&15,id:u[j+15],
            p:[...f.slice(j,j+3)],v:[...f.slice(j+4,j+7)]})
        }
        const checksum=await crypto.subtle.digest("SHA-256",payload)
        const channel=[...new Uint8Array(checksum)].map(v=>v.toString(16).padStart(2,"0")).join("")
        return {tick,frame,live,rows:rows.slice(0,4),channel,digest:before}
      }
      const device=JSON.parse(r.report()).device
      return {backend:device.backend,clock:device.timestampsAvailable}
    },{seed:game.seed,cam})
    stats.backend=result.backend
    const snap=sequence[0],again=targets.at(-1)
    for(const [index,tick] of [...sequence,again].entries()){
      const restored=index===sequence.length
      if(restored)await page.evaluate(()=>g.restore(globalThis.checkpoint))
      const digest=await page.evaluate(t=>stepTo(t),tick)
      const check=game.commits.find(row=>row[0]===tick)
      if(check)assert.equal(digest,check[1],"Native mismatch "+mode+" at "+tick)
      if(tick===snap)await page.evaluate(()=>{globalThis.checkpoint=g.save()})
      if(!targets.includes(tick))continue
      const label=mode+"-"+tick+(restored?"-again":"")
      const packet=await page.evaluate(()=>measure())
      const sample=samples.find(s=>s.tick===tick)
      const expected=rig?[...sample.pair.map(x=>x.marker),...sample.pair.map(x=>x.point)]:
        [sample.left.position,sample.right.position]
      const errors=expected.map((value,i)=>{
        const row=packet.rows[i]
        assert.equal(row.slot,i%2)
        assert.equal(row.emitter,Math.floor(i/2))
        return distance(row.p,value)
      })
      const maxError=Math.max(...errors)
      assert(maxError<.00001,mode+" "+tick+" renderer vs query "+maxError)
      const velocityError=rig?Math.max(...sample.pair.map((x,i)=>distance(packet.rows[i+2].v,x.velocity))):null
      if(rig)assert(velocityError<.00001,"renderer velocity vs query "+velocityError)
      const png=await page.screenshot({path:join(out,label+".png")})
      const row={label,tick,digest,live:packet.live,frame:packet.frame,maxError,restored,
            positions:packet.rows.slice(0,expected.length).map(p=>p.p),
            rows:packet.channel,velocityError,png:hash(png)}
      if(restored){
        const first=stats.frames.find(x=>x.tick===tick)
        for(const field of ["digest","rows","live"])assert.equal(row[field],first[field])
        row.repeat=await difference(first.label,label)
        assert.equal(row.repeat.changed,0)
      }
      if(mode!=="previous"&&!rig){
        const old=report.views.previous.frames.find(x=>x.tick===tick&&x.restored===restored)
        assert.equal(row.live,old.live)
        if(mode==="instance"){
          row.delta=await difference(old.label,label)
          assert(row.delta.changed>400)
        }else{
          assert.equal(old.rows,row.rows)
          assert.equal(old.png,row.png)
        }
      }
      stats.frames.push(row)
      await save()
    }
    stats.matches=game.commits.length
    console.log(mode,stats.matches,stats.frames.map(f=>[f.tick,f.live,f.maxError,f.delta?.changed??0]))
  },{width,height,root:game.export,client:game.client,content:game.client,compact:profile==="compact",fixedProducts:true})
}
report.verified=true
await save()
