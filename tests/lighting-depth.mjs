// Measure each lighting-depth feature against a draw of the same frame with
// that one feature switched off. Readings come from resolved linear HDR.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from './harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const round=v=>typeof v==='number'?+v.toFixed(4):v

// Draws `variants` of one camera and returns, for each named region (in
// fractions of the frame), the mean luminance of every variant.
async function compare(page,camera,variants,regions,frames=40){
  return page.evaluate(async({camera,variants,regions,frames})=>{
    const before=g.digest()
    const out={regions:{},report:{},gpu:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,frames)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal.slice(2)
      const px=c.debug?await r.linearPixels(0,0,w,h):await r.resolvedPixels(0,0,w,h)
      for(const [region,[x0,y0,x1,y1]] of Object.entries(regions)){
        let sum=0,count=0
        for(let y=Math.floor(y0*h);y<Math.ceil(y1*h);y++)for(let x=Math.floor(x0*w);x<Math.ceil(x1*w);x++){
          const i=3*(y*w+x);sum+=(px[i]+px[i+1]+px[i+2])/3;count++
        }
        (out.regions[region]??={})[name]=sum/count
      }
      out.report[name]=report.shading
      out.gpu[name]=r.timings()[1]
    }
    if(g.digest()!==before)throw Error('Lighting changed the authoritative game')
    return out
  },{camera,variants,regions,frames})
}

const results={}
for(const compact of [false,true]){
  const profile=compact?'compact':'standard'
  const output=join(folder,'lighting-depth-'+profile)
  await mkdir(output,{recursive:true})
  const row=results[profile]={}
  await fixture(async(page,errors)=>{
    await page.evaluate(async()=>{for(const p of meta.pages.slice(1))await load(p.id);g.advance(10)})

    // Ambient occlusion: creases darken, open ground does not, and a
    // crease in direct light keeps more of its light than one in ambient.
    const view={eye:[0,2.4,5.5],target:[0,.5,-.5],fov:45}
    const ao=await compare(page,view,{on:{},off:{shading:{ambientOcclusion:false}}},{
      open:[.42,.80,.58,.92],wall:[.42,.10,.58,.22],crease:[.40,.445,.60,.465],
      ambientBase:[.70,.605,.79,.625],litBase:[.20,.605,.28,.625]})
    await page.screenshot({path:join(output,'occlusion.png')})
    const kept=Object.fromEntries(Object.entries(ao.regions).map(([k,v])=>[k,v.on/v.off]))
    row.occlusion={kept,settings:ao.report.on.ambientOcclusion,gpuMs:ao.gpu}
    console.log(profile,'occlusion kept',Object.fromEntries(Object.entries(kept).map(([k,v])=>[k,round(v)])),
      'timing',ao.report.on.ambientOcclusion.timing,ao.report.off.ambientOcclusion.timing)
    check(kept.open>.98&&kept.wall>.99,'Occlusion darkened an open surface')
    check(kept.crease<.9,'The wall and ground crease kept its ambient light')
    check(kept.ambientBase<.82,'A box resting on the ground kept its ambient light')
    check(kept.litBase>kept.ambientBase+.1,'Occlusion removed direct light')
    check.equal(ao.report.on.ambientOcclusion.enabled,true)
    check.equal(ao.report.on.ambientOcclusion.depthTaps,compact?12:24)
    check.equal(ao.report.off.ambientOcclusion.enabled,false)
    check.equal(ao.report.off.ambientOcclusion.depthTaps,0)

    // Light clusters: a lamp past row 64 and 800 m from the origin lights
    // the ground, and a cell keeps more than eight lamps. The control asks
    // for the fixed grid: the first 64 lamps, eight per 8 m cell.
    const direct={debug:1,alpha:1}
    const fixed={shading:{lightClusters:false}}
    const far=await compare(page,{eye:[1000,5,47],target:[1000,0,40],fov:40,...direct},{on:{},off:fixed},{pool:[.45,.45,.55,.55]},24)
    await page.screenshot({path:join(output,'clusters-far.png')})
    const ring=await compare(page,{eye:[0,6,48],target:[0,0,40],fov:40,...direct},{on:{},off:fixed},{pool:[.47,.47,.53,.53]},24)
    await page.screenshot({path:join(output,'clusters-ring.png')})
    const lighting=await page.evaluate(()=>JSON.parse(r.report()).lighting)
    row.clusters={far:far.regions.pool,ring:ring.regions.pool,settings:far.report.on.lightClusters,fixed:far.report.off.lightClusters}
    console.log(profile,'clusters',{far:far.regions.pool,ring:ring.regions.pool},far.report.on.lightClusters,far.report.off.lightClusters.timing)
    check.equal(lighting.lights,133)
    check.equal(far.report.on.lightClusters.enabled,true)
    check.equal(far.report.on.lightClusters.levels,compact?2:3)
    check.equal(far.report.on.lightClusters.extentM,compact?512:2048)
    // The compact levels end 256 m from the focus, so the rest of the
    // street saturates into edge cells that no visible point reads.
    check.equal(far.report.on.lightClusters.overflow>0,compact)
    check.deepEqual([far.report.off.lightClusters.levels,far.report.off.lightClusters.lightLimit,far.report.off.lightClusters.cellLimit],[1,64,8])
    check(far.regions.pool.on>.02,'A lamp beyond row 64 must light the ground')
    check(far.regions.pool.off<far.regions.pool.on*.05,'The fixed grid cannot hold light 113')
    const share=ring.regions.pool.off/ring.regions.pool.on
    check(Math.abs(share-8/12)<.04,'Twelve equal lamps in one cell must all contribute, eight in the control: '+share)
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
await writeFile(join(folder,'lighting-depth.json'),JSON.stringify({build:game.build,results},null,2))
