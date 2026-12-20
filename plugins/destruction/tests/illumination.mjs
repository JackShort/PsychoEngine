// Use the ordinary shipped chip material. Linear samples come from the real
// frame immediately before temporal resolve, masked by radial chip depth.
import assert from "node:assert/strict"
import {join,resolve} from "node:path"
import {pathToFileURL} from "node:url"
import {readFile,writeFile,mkdir} from "node:fs/promises"
const root=resolve(process.argv[2])
const sdk=process.env.ENGINE_HOME
const {fixture}=await import(pathToFileURL(join(sdk,"tests/runtime/harness.mjs")))
const route=JSON.parse(await readFile(join(root,"route.json"),"utf8"))
const expected=Object.fromEntries(route.checkpoints.map(row=>[row.tick,row.digest]))
const client="app-"+route.build, summary={}
for(const compact of [false,true]){
 const profile=compact?"compact":"standard"
 const width=compact?640:896,height=compact?360:504
 const out=join(root,profile)
 await mkdir(out,{recursive:true})
 const log=summary[profile]={}
 await fixture(async (page,errors)=>{
   await page.evaluate(async()=>{
    await Promise.all(meta.pages.slice(1).map(k=>load(k.id)))
    window.lampTrial=async(tick,config,tag)=>{
      if(g.tick()<tick)g.advance(tick-g.tick())
      const digest=g.digest()
      const camera={eye:[0,1.55,3.],target:[0,1.55,0],fov:29,alpha:1,seconds:tick/60,cut:true,
            effects:false,scale:1,jitter:false,...config}
      await draw(camera,4)
      const report=JSON.parse(r.report()), graph=JSON.parse(r.frame_graph())
      const snapshot=await r.diagnosticHistory(g)
      const data=new Float16Array(snapshot.input.buffer,snapshot.input.byteOffset,snapshot.input.byteLength/2)
      const sum=[0,0,0], sample=[]
      let count=0,peak=0
      for(let i=0;i<data.length;i+=4){
        if(data[i+3]<2.69||data[i+3]>3.5)continue
        count++
        for(let j=0;j<3;j++) {
          const v=data[i+j]
          if(!Number.isFinite(v)||v<0.)throw Error("non-physical radiance")
          peak=Math.max(v,peak)
          sum[j]+=v
        }
        sample.push(i)
      }
      const pkg=report.extensions.packages.find(p=>p.id==="destruction")??report.extensions.packages[0]
      const pass=pkg.passes.find(p=>p.id==="fragmentDraw")??pkg.passes.at(-1)
      const stage=graph.stages.find(s=>s.name==="plugin.destruction.fragmentDraw")
      if(!stage)throw Error("missing chip pass")
      if(g.digest()!==digest)throw Error("light changed game")
      const initial=window.initial
      if(!initial)window.initial={data,sample}
      let overlap=0,diff=0
      const lambda=[.2126,.7152,.0722]
      const scale=sum.map(x=>x/Math.max(count,1))
      if(initial)for(const i of initial.sample){
        if(Math.abs(data[i+3]-initial.data[i+3])>.003)continue
        overlap++
        for(let j=0;j<3;j++)diff+=Math.abs(data[i+j]-initial.data[i+j])*lambda[j]
      }
      return {tick:g.tick(),digest,frame:report.extensions.frame,stage,peak,count,
          mean:scale,luma:scale.reduce((s,v,i)=>s+lambda[i]*v,0),
          common:overlap,delta:diff/Math.max(1,overlap),
          mode:pass.lighting,executed:pass.executed,cost:report.extensions.lighting}
    }
   })
   const take=async(tag,tick,options={lights:[],boxes:[]})=>{
     const row=log[tag]=await page.evaluate(a=>lampTrial(...a),[tick,options,tag])
     await page.screenshot({path:join(out,tag+".png")})
     console.log(profile,tag,row.count,row.mean,row.luma,row.delta)
     await writeFile(join(out,"readings.json"),JSON.stringify(log,null,2)+"\n")
     assert.equal(row.digest,expected[tick])
     assert.equal(row.tick,tick)
     assert.ok(row.executed&&row.count>800)
     assert.deepEqual(row.mode,{version:1,directional:true,local:true})
     assert.equal(row.cost.bytes,1200)
     assert.equal(row.cost.sunFilterTaps,compact?1:4)
     for(const plane of ["shadowNear","shadowFar"])assert.ok(row.stage.reads.includes(plane))
     for(const group of ["lights","scene BVH","plugin.lighting"])assert.ok(row.stage.bufferGroups.includes(group))
     return row
   }
   const roof=await take("sunlit",8)
   const lamp={pos_radius:[.05,1.6,1.74,6],color_watts:[1,.22,.025,52]}
   const amber=await take("warm",8,{lights:[lamp],boxes:[]})
   const cool=await take("cool",8,{lights:[{...lamp,color_watts:[.04,.21,1,52]}],boxes:[]})
   const stop={min:[-1.3,.35,.5,0],max:[1.3,2.75,.7,0],albedo:[.5,.5,.5,0]}
   const partial=await take("filter",8,{lights:[lamp],boxes:[{...stop,albedo:[.5,.5,.5,-.4]}]})
   const dark=await take("opaque",8,{lights:[lamp],boxes:[stop]})
   const many=await take("eight",8,{lights:Array(8).fill({...lamp,color_watts:[1,.22,.025,6.5]}),boxes:[]})
   const reset=await take("restored",8)
   const shade=await take("shade",9)
   const light=await take("reopened",10)
   assert.equal(errors.length,0,errors.join("\n"))
   const add=(r,k)=>r.mean[k]-roof.mean[k]
   assert.ok(add(amber,0)>.03&&add(amber,0)>8*add(amber,2))
   assert.ok(add(cool,2)>.03&&add(cool,2)>8*add(cool,0))
   assert.ok(dark.delta<.003&&reset.delta<.003)
   assert.ok(Math.abs(partial.delta/amber.delta-.6)<.025)
   assert.ok(Math.abs(many.delta/amber.delta-1)<.025)
   assert.equal(many.cost.localSources,8)
   assert.ok(shade.common>.96*roof.count&&light.common>.96*roof.count)
   assert.ok(shade.luma<.85*roof.luma,"roof shadow missing")
   assert.ok(Math.abs(light.luma/roof.luma-1)<.04)
 },{root:join(root,"web"),client,content:client,width,height,compact})
}
await writeFile(join(root,"checks.json"),JSON.stringify(summary,null,2)+"\n")
