// Test all three late fabric passes on the public standalone player. Sample
// scene-linear half-floats before tone mapping. Never measure the PNGs.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {createHash} from 'node:crypto'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const {fixture}=await import(pathToFileURL(path.join(process.env.ENGINE_HOME,'tests/runtime/harness.mjs')))
const folder=path.resolve(process.argv[2])
const receipt=JSON.parse(await readFile(path.join(folder,'scene.json')))
const {dist:root,build,modern,positions,lock}=receipt,client='app-'+build
const player=createHash('sha256').update(await readFile(path.join(root,client,'player_bg.wasm'))).digest('hex')
const proof={lock,modern,build,player,profiles:{}}
const failures=[]
const names=['fabricDraw','surfaceDraw','garmentDraw']
for(const compact of [false,true]){
 const profile=compact?'compact':'standard'
 const width=compact?640:896,height=width/2
 const out=path.join(folder,profile)
 await mkdir(out,{recursive:true})
 const rows=proof.profiles[profile]={width,height}
 await fixture(async(page,errors)=>{
    await page.evaluate(async({names,positions,width,height})=>{
       await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
       window.inspectCloth=async(tick,options)=>{
          g.advance(tick-g.tick())
          const digest=g.digest(),eye=[0,1.75,5.2],fov=32
          const cam={eye,target:[0,1.75,0],fov,jitter:false,alpha:1,scale:1,
                     effects:false,cut:true,seconds:g.tick()/60,...options}
          await draw(cam,6)
          const report=JSON.parse(r.report())
          const graph=JSON.parse(r.frame_graph())
          const snapshot=await r.diagnosticHistory(g)
          const data=new Float16Array(snapshot.input.buffer,snapshot.input.byteOffset,snapshot.input.byteLength/2)
          if(data.length!==4*width*height)throw Error('unexpected resolution '+data.length)
          const radius=Math.floor(height*.045)
          const sample=x=>{
            const px=Math.round(width*.5+x*height/(2*Math.tan(fov*Math.PI/360)*eye[2]))
            const avg=[0,0,0]
            for(let j=-radius;j<radius;j++) for(let i=-radius;i<radius;i++) {
              const k=4*((height*.5+j)*width+(px+i))
              for(let c=0;c<3;c++)avg[c]+=data[k+c]/(4*radius*radius)
            }
            return avg
          }
          const stages=names.map(n=>graph.stages.find(s=>s.name==='plugin.cloth.'+n))
          const passes=report.extensions.packages[0].passes.slice(-3)
          if(g.digest()!==digest)throw Error('presentation changed the game')
          return {tick,digest,frame:report.extensions.frame,cost:report.extensions.lighting,
             stages,passes,samples:positions.map(sample)}
       }
    },{names,positions,width,height})
    const read=async(tag,tick,options={},shot=false)=>{
      const row=rows[tag]=await page.evaluate(a=>inspectCloth(...a),[tick,options])
      console.log(profile,tag,row.samples.map(c=>c.map(v=>+v.toFixed(4))))
      if(shot)await page.screenshot({path:path.join(out,tag+'.png')})
      await writeFile(path.join(folder,'reading.json'),JSON.stringify(proof,null,2)+'\n')
      try{
      check.equal(row.passes.length,3)
      for(const pass of row.passes) {
        check(pass.executed)
        if(modern)check.deepEqual(pass.lighting,{version:1,local:true,directional:true})
      }
      if(modern) {
        check.equal(row.cost.bytes,1200)
        check.equal(row.cost.sunFilterTaps,compact?1:4)
        check.equal(row.cost.proxyVisitLimit,128)
        check.equal(row.cost.localSources,options.lights?.length??0)
        for(const stage of row.stages){
           for(const v of ['shadowNear','shadowFar'])check(stage.reads.includes(v),v)
           for(const v of ['lights','scene BVH','plugin.lighting'])check(stage.bufferGroups.includes(v),v)
        }
      }
      }catch(error){failures.push(profile+' '+tag+' '+error.message)}
      return row.samples
    }
    const covered=await read('covered',8,{},true)
    const exposed=await read('exposed',9,{},true)
    const returned=await read('returned',10)
    const lights=positions.map((x,i)=>({pos_radius:[x,1.75,1.55,1.98],
      color_watts:[+(i===0),+(i===1),+(i===2),65]}))
    const lamps=await read('lamps',10,{lights},true)
    const boxes=[{min:[-3,.4,.62,0],max:[3,3.3,.80,0],albedo:[.4,.4,.4,0]}]
    const blocked=await read('blocked',10,{lights,boxes})
    const litAgain=await read('litAgain',10,{lights})
    for(const tag of ['lamps','blocked','litAgain'])check.equal(rows[tag].digest,rows.returned.digest)
    rows.deltas=names.map((name,i)=>{
      const y=c=>(c[0]+c[1]+c[2])/3
      const sun=y(exposed[i])-Math.max(y(covered[i]),y(returned[i]))
      const lamp=lamps[i][i]-returned[i][i]
      const occluded=blocked[i][i]-returned[i][i]
      const repeat=litAgain[i][i]-lamps[i][i]
      return {name,sun,lamp,occluded,repeat}
    })
    console.log(profile,rows.deltas)
    for(const {name,sun,lamp,occluded,repeat} of rows.deltas){
      try{
      check(modern?sun>.04:Math.abs(sun)<.025,name+' sun '+sun)
      check(modern?lamp>.04:Math.abs(lamp)<.01,name+' lamp '+lamp)
      check(Math.abs(occluded)<.012,name+' occluded '+occluded)
      check(Math.abs(repeat)<.012,name+' repeat '+repeat)
      }catch(error){failures.push(profile+' '+name+' '+error.message)}
    }
    check.deepEqual(errors,[])
 },{root,client,content:client,width,height,compact})
}
await writeFile(path.join(folder,'measured.json'),JSON.stringify({...proof,failures},null,2)+'\n')
check.deepEqual(failures,[])
await writeFile(path.join(folder,'receivers.json'),JSON.stringify(proof,null,2)+'\n')
console.log('Directional and local reception checks passed',lock,build)
