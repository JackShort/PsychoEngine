// Reuse one immutable battle export with either Wasm client. Capture
// material 20 directly from each actor's visibility pass. A camera cut
// resets temporal history, while a second visit tests held poses.
import fs from 'node:fs'
import path from 'node:path'
import assert from 'node:assert/strict'
import {createHash} from 'node:crypto'
import {fixture} from './harness.mjs'

const args=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const {root='target',content='demo',client='client'}=args
const out=path.resolve(args.out||'target/model-cloth')
const width=Number(args.width||1024),height=Number(args.height||640)
const compact=args.compact==='true'
const hash=(dir,file)=>createHash('sha256').update(fs.readFileSync(path.join(root,dir,file))).digest('hex')
const report={width,height,compact,client:hash(client,'player_bg.wasm'),
  world:hash(content,'world.json'),code:hash(content,'orders.psbc'),shots:[]}
fs.mkdirSync(out,{recursive:true})

function prepare(){
  const roster=()=>JSON.parse(r.diagnosticRoster(g)).roster
  const usage=()=>{
    const {batches}=JSON.parse(r.diagnosticRoster(g))
    const sum=field=>batches.reduce((n,b)=>n+b[field],0)
    return {draws:sum('calls'),triangles:sum('triangles'),vertices:sum('vertices'),
      palettes:sum('palettes'),paletteBytes:sum('paletteBytes'),memory:info().geometry.bytes}
  }
  const info=()=>JSON.parse(r.report())
  const overview={eye:[11,53,58],target:[0,0,0],fov:57}
  const options=(camera,extra={})=>({...camera,alpha:1,jitter:false,seconds:g.tick()/60,
    audit:true,cut:true,clearGi:true,...extra})
  const setup=async tick=>{
    for(const p of meta.pages.slice(1))await load(p.id)
    if(tick>0)g.advance(tick)
    await draw(options(overview),3)
    const candidates=roster().filter(b=>b.owner===1&&b.allocated)
    function pick(kind,dx,dz){
      const list=candidates.filter(b=>b.kind===kind&&b.role!=='crew')
      const score=b=>{
        const [x,,z]=b.world,h=b.heading
        return dx*(x*Math.cos(h)-z*Math.sin(h))+dz*(x*Math.sin(h)+z*Math.cos(h))
      }
      list.sort((a,b)=>score(b)-score(a))
      if(!list.length)throw Error('Missing actor '+kind+' in '+candidates.map(b=>b.kind))
      return list[0].tag
    }
    const cast=info().cast
    return {tick:g.tick(),digest:g.digest(),soldiers:cast.soldiers,mounts:cast.mounts,
      vehicles:cast.vehicles,rigged:!!cast.humanRig&&!!cast.horseRig,
      rider:pick('rider',.72,-1),foot:pick('body',-.56,-1),...usage()}
  }
  const half=x=>{
    const e=(x>>10)&31,m=x&1023
    if(e===31)throw Error('Nonfinite textile data')
    return (x&32768?-1:1)*(e===0?m*2**-24:(1+m/1024)*2**(e-15))
  }
  async function cloth({tag,camera,offset,wind=1,advance=0}){
    if(advance)g.advance(advance)
    const state=g.digest(),save=g.save()
    const before=roster().find(b=>b.tag===tag)
    if(!camera){
      const [dx,dy,dz,target,fov]=offset
      const [x,y,z]=before.world,h=before.heading
      camera={eye:[x+dx*Math.cos(h)+dz*Math.sin(h),y+dy,z-dx*Math.sin(h)+dz*Math.cos(h)],
        target:[x,y+target,z],fov}
    }
    await draw(options(camera,{wind}),6)
    const actor=roster().find(b=>b.tag===tag)
    const data=await r.diagnosticFrame(g,JSON.stringify({passes:['ids','normals','albedo']}))
    const bits=new Uint32Array(data.sight.buffer,data.sight.byteOffset,data.sight.byteLength/4)
    const words=a=>new Uint16Array(a.buffer,a.byteOffset,a.byteLength/2)
    const color=words(data.albedo),normal=words(data.normals)
    const [w,h]=info().internal
    const sheet=member=>{
      let count=0,invalid=0,material=0,s=0,ss=0
      const sum=[0,0,0],ab=[0,0,0],lo=[w,h],hi=[0,0]
      for(let i=0;i<bits.length;i+=4){
        if(bits[i]!==member)continue
        count++
        if(bits[i+1]!==21)continue
        material++
        const x=(i>>2)%w,y=Math.floor((i>>2)/w)
        lo[0]=Math.min(lo[0],x);lo[1]=Math.min(lo[1],y)
        hi[0]=Math.max(hi[0],x);hi[1]=Math.max(hi[1],y)
        let d=0
        for(let k=0;k<3;k++){
          const c=half(color[i+k]),n=half(normal[i+k])
          ab[k]+=c;sum[k]+=n;d+=n*n
        }
        if(Math.abs(d-1)>.025)invalid++
        const yLinear=.2126*half(color[i])+.7152*half(color[i+1])+.0722*half(color[i+2])
        s+=yLinear;ss+=yLinear*yLinear
      }
      const n=Math.max(material,1)
      return {count,material,invalid,lo,hi,meanColor:ab.map(a=>a/n),normalSpread:
        Math.sqrt(Math.max(0,1-(Math.hypot(...sum)/n)**2)),albedoDeviation:Math.sqrt(Math.max(0,ss/n-(s/n)**2))}
    }
    return {tick:g.tick(),tag,unchanged:g.save()===save&&g.digest()===state,digest:state,
      camera,wind,heading:actor.heading,speed:actor.speed,tier:actor.tier,
      seat:actor.seat,driver:sheet(tag),blanket:actor.mount?sheet(actor.mount):null,
      ...usage()}
  }
  Object.assign(window,{setup,cloth,roster,info,overview,options})
}
await fixture(async page=>{
  report.browser=page.context().browser().version()
  await page.evaluate(prepare)
  report.ledger=await page.evaluate(t=>setup(t),Number(args.tick||193))
  const {soldiers,mounts,vehicles,rigged,rider,foot}=report.ledger
  assert.deepEqual([soldiers,mounts,vehicles,rigged],[200,40,8,true])
  const capture=async(name,options)=>{
    const shot=await page.evaluate(o=>cloth(o),options)
    report.shots.push({...shot,name})
    await page.screenshot({path:path.join(out,name+'.png')})
    console.log(name,shot.tag,shot.driver.material,shot.blanket?.material,shot.driver.normalSpread)
    assert(shot.unchanged&&shot.driver.invalid===0&&(!shot.blanket||shot.blanket.invalid===0))
    return shot
  }
  const first=await capture('rear',{tag:rider,offset:[.81,2.17,-2.76,1.64,48]})
  await capture('saddle',{tag:rider,offset:[2.29,1.61,-1.06,1.49,50]})
  await capture('foot',{tag:foot,offset:[-.76,1.44,-2.37,1.15,43]})
  const wind=await capture('gust',{tag:rider,camera:first.camera,wind:2})
  if(!args.explore){
    assert(first.driver.material>160&&first.blanket.material>20,'Rear camera lost a garment')
    assert(report.shots[1].blanket.material>100,'Profile camera lost the blanket')
    assert(report.shots[2].driver.material>120,'Lost infantry cape')
    assert(first.driver.material!==wind.driver.material,'Wind did not reach the hem')
  }
  report.replay=await page.evaluate(async tag=>{
    const save=g.save(),digest=g.digest(),tick=g.tick()
    g.seek(0)
    g.advance(tick)
    await draw(options(overview))
    const same=digest===g.digest()
    const actor=roster().find(b=>b.tag===tag)
    g.restore(save)
    return {same,restored:g.save()===save,seat:actor.seat}
  },rider)
  assert(report.replay.same&&report.replay.restored)
  fs.writeFileSync(path.join(out,'study.json'),JSON.stringify(report,null,2))
},{root,content,client,width,height,compact})
