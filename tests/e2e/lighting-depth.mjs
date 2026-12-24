// Measure each lighting-depth feature against a draw of the same frame with
// that one feature switched off. Readings come from resolved linear HDR.
import {strict as check} from 'node:assert'
import {readFile,writeFile,mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const round=v=>typeof v==='number'?+v.toFixed(4):v

// Where a world point lands in the frame, as fractions from the top left.
function project(camera,point,aspect){
  const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
  const unit=a=>a.map(v=>v/Math.hypot(...a))
  const dir=unit(sub(camera.target,camera.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const v=sub(point,camera.eye),z=dot(v,dir),t=Math.tan(camera.fov*Math.PI/360)
  return [.5+dot(v,right)/(2*z*t*aspect),.5-dot(v,up)/(2*z*t)]
}
// Draws `variants` of one camera and returns, for each named region (in
// fractions of the frame), the mean luminance of every variant. `tracks`
// are named lists of frame positions, each read as a 3 x 3 pixel mean.
async function compare(page,camera,variants,regions,frames=40,tracks={}){
  return page.evaluate(async({camera,variants,regions,frames,tracks})=>{
    const before=g.digest()
    const out={regions:{},report:{},gpu:{},tracks:{}}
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
      for(const [track,points] of Object.entries(tracks)){
        (out.tracks[track]??={})[name]=points.map(([u,v])=>{
          let sum=0
          for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
            const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5)+dx)),y=Math.min(h-1,Math.max(0,Math.round(v*h-.5)+dy))
            sum+=(px[3*(y*w+x)]+px[3*(y*w+x)+1]+px[3*(y*w+x)+2])/27
          }
          return sum
        })
      }
      out.report[name]=report.shading
      out.gpu[name]=r.timings()[1]
    }
    if(g.digest()!==before)throw Error('Lighting changed the authoritative game')
    return out
  },{camera,variants,regions,frames,tracks})
}

// Like compare, but returns the 3 x 3 pixel mean of each channel at every
// point, in the linear view the camera's debug mode selects.
async function probe(page,camera,variants,points,frames=20){
  return page.evaluate(async({camera,variants,points,frames})=>{
    const out={points:{},report:{}}
    for(const [name,extra] of Object.entries(variants)){
      const c={...camera,jitter:false,effects:false,seconds:g.tick()/60,...extra}
      await draw({...c,cut:true,clearGi:true},1)
      await draw(c,frames)
      const report=JSON.parse(r.report())
      const [w,h]=report.internal.slice(2)
      const px=await r.linearPixels(0,0,w,h)
      for(const [point,list] of Object.entries(points)){
        (out.points[point]??={})[name]=list.map(([u,v])=>{
          const sum=[0,0,0]
          for(let dy=-1;dy<=1;dy++)for(let dx=-1;dx<=1;dx++){
            const x=Math.min(w-1,Math.max(0,Math.round(u*w-.5)+dx)),y=Math.min(h-1,Math.max(0,Math.round(v*h-.5)+dy))
            for(let k=0;k<3;k++)sum[k]+=px[3*(y*w+x)+k]/9
          }
          return sum
        })
      }
      out.report[name]=report.shading
    }
    return out
  },{camera,variants,points,frames})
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
    // Occlusion darkens the opaque light seen through a blended surface,
    // not the surface's own light, so the crease behind the pane loses less.
    const behind=await compare(page,view,{on:{},off:{shading:{ambientOcclusion:false}}},{},40,
      {pane:[project(view,[-5,.1,-2.8],960/540)],bare:[project(view,[5,.1,-2.8],960/540)]})
    const lost=Object.fromEntries(Object.entries(behind.tracks).map(([k,v])=>[k,1-v.on[0]/v.off[0]]))
    row.occlusion.behindPane=lost
    console.log(profile,'occlusion lost behind a pane',lost)
    check(lost.bare>.1,'The bare crease must lose ambient light')
    check(lost.pane<.7*lost.bare,'A blended surface must not be darkened by the occlusion behind it')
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
    check.equal(lighting.lights,134) // The decal row adds one key light to 133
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
    // The control keeps the eight that are strongest in the middle of the cell, so a little more than 8/12.
    check(share>8/12-.02&&share<8/12+.08,'Twelve equal lamps in one cell must all contribute, eight in the control: '+share)

    // Sun shadows. The fixture has no sun of its own, so each draw sets one
    // from the west. The fin's shadow edge is sharp at its base and wide at
    // its tip under the soft filter. Two towers stand beyond the near and
    // far cascades, the second beyond the compact profile's reach.
    const sun={sun:[-.55,.62,0],strength:4}
    const aspect=960/540
    const finView={eye:[3,7,-54],target:[3,0,-60],fov:45}
    const step=.015
    const across=x=>Array.from({length:81},(_,k)=>project(finView,[x,.04,-61.6+k*step],aspect))
    const fin=await compare(page,{...finView,...sun},{soft:{},hard:{shading:{softShadows:false}}},{},40,{base:across(.6),tip:across(4.6)})
    await page.screenshot({path:join(output,'shadow-edge.png')})
    // Metres of the edge between 10% and 90% of its light.
    const edge=line=>{const lo=Math.min(...line),hi=Math.max(...line);return step*line.filter(v=>v>lo+.1*(hi-lo)&&v<lo+.9*(hi-lo)).length}
    const edges=Object.fromEntries(['soft','hard'].map(k=>[k,{base:edge(fin.tracks.base[k]),tip:edge(fin.tracks.tip[k])}]))
    const towerView={eye:[0,160,-100],target:[0,0,-300],fov:90}
    const spots={mid:[170,.04,-300],midOpen:[170,.04,-285],far:[-330,.04,-300],farOpen:[-330,.04,-285]}
    const towers=await compare(page,{...towerView,...sun},{on:{},pair:{shading:{shadowCascades:false}}},{},40,
      Object.fromEntries(Object.entries(spots).map(([k,p])=>[k,[project(towerView,p,aspect)]])))
    await page.screenshot({path:join(output,'shadow-distant.png')})
    const lit=(k,variant)=>towers.tracks[k][variant][0]/towers.tracks[k+'Open'][variant][0]
    const reach={mid:{on:lit('mid','on'),pair:lit('mid','pair')},far:{on:lit('far','on'),pair:lit('far','pair')}}
    row.shadows={edges,reach,settings:towers.report.on.sunShadows,soft:fin.report.soft.sunShadows}
    console.log(profile,'shadows',edges,reach,towers.report.on.sunShadows)
    check.equal(towers.report.on.sunShadows.cascades,compact?3:4)
    check.equal(towers.report.pair.sunShadows.cascades,2)
    check.equal(fin.report.soft.sunShadows.softShadows,!compact)
    check.equal(fin.report.hard.sunShadows.filterTaps,0)
    check(reach.mid.on<.6,'A tower 150 m from the focus must cast a shadow')
    check(reach.mid.pair>.9&&reach.far.pair>.9,'The near and far pair cannot reach either tower')
    if(compact)check(reach.far.on>.9,'The compact profile has no cascade at 330 m')
    else check(reach.far.on<.6,'A tower 360 m from the focus must cast a shadow')
    check(edges.hard.tip<.1&&edges.hard.base<.1,'The fixed comparison must keep a narrow edge')
    if(!compact){
      check(edges.soft.base<.1,'A shadow must stay sharp beside its caster')
      check(edges.soft.tip>.12&&edges.soft.tip>2.5*edges.soft.base,'A shadow must widen away from its caster')
    }

    // Refraction. Lines of points cross each glass piece at the height of
    // its centre, on the plane of the glass.
    const glassView={eye:[1.5,1,86],target:[1.5,1,80],fov:40}
    const line=(x0,y)=>Array.from({length:81},(_,k)=>project(glassView,[x0+.01*k,y,80],aspect))
    // Beside the post, on the side away from the ball's axis, the bent ray
    // lands on the post's pixels. The post is several times brighter than
    // a bar, so a refracted copy of it would stand out there.
    const beside=[]
    for(const y of [.65,.75,.85])for(let d=.02;d<.15;d+=.01)beside.push(project(glassView,[-.27-d,y,81.2],aspect))
    const glass=await compare(page,glassView,{on:{},off:{shading:{refraction:false}}},{},40,
      {ball:line(-.9,1.2),pane:line(1.1,1),rough:line(3.1,1),red:Array.from({length:41},(_,k)=>project(glassView,[2.3+.01*k,1,80],aspect)),open:line(1.1,1.75),beside})
    await page.screenshot({path:join(output,'refraction.png')})
    const change=k=>{const {on,off}=glass.tracks[k];return on.reduce((a,v,i)=>a+Math.abs(v-off[i]),0)/off.reduce((a,v)=>a+v,0)}
    const contrast=v=>(Math.max(...v)-Math.min(...v))/(Math.max(...v)+Math.min(...v))
    const refraction={ball:change('ball'),pane:change('pane'),open:change('open'),
      beside:Math.max(...glass.tracks.beside.on)/Math.max(...glass.tracks.open.on),
      roughContrast:{on:contrast(glass.tracks.rough.on),off:contrast(glass.tracks.rough.off)},
      red:glass.tracks.red.on.reduce((a,v)=>a+v,0)/glass.tracks.red.off.reduce((a,v)=>a+v,0),settings:glass.report.on.refraction}
    row.refraction=refraction
    console.log(profile,'refraction',refraction)
    check.equal(glass.report.on.refraction.enabled,true)
    check.equal(glass.report.on.refraction.drawn,true)
    check.equal(glass.report.off.refraction.drawn,false)
    check.equal(glass.report.on.refraction.sceneTaps,compact?1:6)
    check(refraction.ball>.2,'A glass ball must bend the bars behind it')
    check(refraction.pane<.03,'A thin flat pane seen head on must leave the bars in place')
    check(refraction.open<.005,'Refraction must not change pixels outside glass')
    check(refraction.beside<1.3,'A surface in front of glass must not be refracted into it')
    check(refraction.roughContrast.off>.5,'The bars must show through the rough pane without refraction')
    check(refraction.roughContrast.on<.6*refraction.roughContrast.off,'Rough glass must blur the bars behind it')
    check(refraction.red<.75,'Red glass must absorb the green and blue of the bars behind it')

    // Decals. Each point is a 3 x 3 pixel mean of linear base colour, read
    // through the base colour view so that light does not enter the result.
    const decalView={eye:[0,7,128],target:[0,.5,119.5],fov:45,debug:7}
    const marks={
      red:[-3,.04,118],redWall:[-3,.6,116.66],
      yellow:[2,1.5,116.66],yellowSide:[2.3,2.2,116.66],yellowAbove:[2,2.8,116.66],yellowBeside:[2.8,1.5,116.66],
      green:[0,.04,120],greenRim:[.75,.04,120],greenCorner:[.9,.04,120.9],
      blueFloor:[2.2,.04,121.6],blueTop:[3,1.04,121],blueSide:[3,.6,121.51],
      bare:[-.5,.04,122.5],bareWall:[1,1.5,116.66],
    }
    const paint=await compare(page,decalView,{on:{},off:{shading:{decals:false}}},{},20,
      Object.fromEntries(Object.entries(marks).map(([k,p])=>[k,[project(decalView,p,aspect)]])))
    await page.screenshot({path:join(output,'decals.png')})
    const painted=k=>paint.tracks[k].on[0]/paint.tracks[k].off[0]
    // The material view holds roughness, metalness and occlusion. The floor
    // is 0.9 rough and the green decal sets 0.2.
    const finish=await compare(page,{...decalView,debug:15},{on:{},off:{shading:{decals:false}}},{},20,
      {green:[project(decalView,marks.green,aspect)],bare:[project(decalView,marks.bare,aspect)]})
    const sheen={green:finish.tracks.green.on[0]/finish.tracks.green.off[0],bare:finish.tracks.bare.on[0]/finish.tracks.bare.off[0]}
    const decals=Object.fromEntries(Object.keys(marks).map(k=>[k,painted(k)]))
    row.decals={kept:decals,sheen,settings:paint.report.on.decals,control:paint.report.off.decals,gpuMs:paint.gpu}
    console.log(profile,'decals',decals,sheen,paint.report.on.decals)
    check.equal(paint.report.on.decals.decals,5)
    check.equal(paint.report.on.decals.active,5)
    check.equal(paint.report.off.decals.active,0)
    check.equal(paint.report.on.decals.overflow,0)
    check.equal(paint.report.on.decals.cellLimit,compact?32:4095)
    check.equal(paint.report.off.decals.enabled,false)
    // Mean of linear RGB, which the engine takes as the square of each
    // authored channel: grey #b0b0b0 is 0.476, the red 0.340, the green
    // 0.196, the blue 0.346 and the yellow 0.555.
    check(Math.abs(decals.red-.340/.476)<.02,'A box decal must replace the floor colour')
    check(Math.abs(decals.redWall-1)<.01&&Math.abs(decals.blueSide-1)<.01,'A decal must not smear along a surface that runs along its projection')
    check(Math.abs(decals.yellow-.555/.476)<.02&&Math.abs(decals.yellowSide-.555/.476)<.02,'A turned decal must project along its own axis')
    check(Math.abs(decals.yellowAbove-1)<.01&&Math.abs(decals.yellowBeside-1)<.01,'A decal must end at its box')
    check(Math.abs(decals.green-.196/.476)<.02,'A disc decal must replace the floor colour at its centre')
    check(decals.greenRim>decals.green+.1&&decals.greenRim<.98,'A soft edge must fade toward the rim')
    check(Math.abs(decals.greenCorner-1)<.01,'A disc must leave the corners of its footprint')
    check(Math.abs(decals.blueFloor-(.5+.5*.346/.476))<.02,'A half-opaque decal must mix with the floor')
    check(Math.abs(decals.blueTop-(.5+.5*.346/.476))<.02,'A decal must cover a crate inside its box')
    check(Math.abs(decals.bare-1)<.005&&Math.abs(decals.bareWall-1)<.005,'Surfaces outside every decal must not change')
    check(Math.abs(sheen.green-1.2/1.9)<.04&&Math.abs(sheen.bare-1)<.005,'A decal with a roughness must replace the roughness under it and nothing else')

    {
    // A textured decal, against the same decal with its maps off (its flat
    // colour across the box) and with every decal off. The sign is 1.6 m
    // across, centred at x -3.5, z 122.2; its texture's top edge is toward
    // -Z. Texture coordinates from the centre map to the floor at 1.6 m each.
    const sign=(u,v)=>project(decalView,[-3.5+1.6*u,.04,122.2+1.6*v],aspect)
    const stripeLine=Array.from({length:49},(_,i)=>sign(-.3+.6*i/48,.02))
    const signPoints={
      border:[sign(.41,0),sign(-.41,0),sign(0,.41),sign(0,-.41)],
      clear:[sign(.49,0),sign(-.49,0),sign(.47,.47)],
      centre:[sign(0,0)],ring:[sign(.16,0),sign(-.16,0),sign(0,.16)],
      stripes:stripeLine,
    }
    const variants={on:{},flat:{shading:{decalMaps:false}},off:{shading:{decals:false}}}
    const texture=await probe(page,decalView,variants,signPoints)
    const look=await probe(page,{...decalView,debug:15},variants,signPoints)
    const bent=await probe(page,{...decalView,debug:5},variants,signPoints)
    const lit=await probe(page,{...decalView,debug:10},variants,signPoints)
    const mean=c=>(c[0]+c[1]+c[2])/3
    const at=(probe,point,variant)=>probe.points[point][variant]
    const lum=at(texture,'stripes','on').map(mean)
    const roughness=at(look,'stripes','on').map(c=>c[0])
    const tilt=at(bent,'stripes','on').map(c=>Math.hypot(c[0]-.5,c[2]-.5))
    const textured={
      border:at(texture,'border','on').map(mean),
      clear:at(texture,'clear','on').map((c,i)=>mean(c)/mean(at(texture,'clear','off')[i])),
      stripes:[Math.min(...lum),Math.max(...lum)],
      flat:mean(at(texture,'centre','flat')[0])/mean(at(texture,'centre','off')[0]),
      borderMetal:at(look,'border','on').map(c=>c[1]),
      stripeMetal:Math.max(...at(look,'stripes','on').map(c=>c[1])),
      roughness:[Math.min(...roughness),Math.max(...roughness)],
      tilt:Math.max(...tilt),flatTilt:Math.max(...at(bent,'stripes','flat').map(c=>Math.hypot(c[0]-.5,c[2]-.5))),
      ring:at(lit,'ring','on').map(mean),centreGlow:mean(at(lit,'centre','on')[0]),
      offGlow:Math.max(...at(lit,'ring','off').map(mean)),
    }
    row.decals.textured={...textured,settings:texture.report.on.decals,flat:texture.report.flat.decals}
    console.log(profile,'textured decal',JSON.stringify(textured,(k,v)=>round(v)))
    check.equal(texture.report.on.decals.textured,1)
    check.deepEqual(texture.report.on.decals.missingSurfaces,[])
    check.equal(texture.report.on.decalMaps.enabled,true)
    check.equal(texture.report.flat.decalMaps.enabled,false)
    check.equal(texture.report.flat.decals.active,5)
    check.equal(texture.report.flat.decals.textured,0)
    // Linear base colour: the border #28282c is about 0.026, the yellow
    // stripe 0.527 and the dark one 0.014.
    check(textured.border.every(v=>v<.05),'The texture must reach the edge of the decal at its own mip')
    check(textured.clear.every(v=>Math.abs(v-1)<.05),'Where the texture is clear the floor must show through')
    check(textured.stripes[0]<.06&&textured.stripes[1]>.4,'The stripes must stay sharp: the mip must follow the decal\'s own footprint')
    check(Math.abs(textured.flat-1/.476)<.03,'With its maps off a textured decal must paint its flat colour')
    check(textured.borderMetal.every(v=>v>.9)&&textured.stripeMetal<.1,'Metalness must come from the texture')
    check(textured.roughness[0]<.4&&textured.roughness[1]>.8,'Roughness must come from the texture')
    check(textured.tilt>.1&&textured.flatTilt<.01,'The texture\'s normal map must bend the floor\'s normal')
    check(textured.ring.every(v=>v>1)&&textured.centreGlow<.05&&textured.offGlow<.01,'The emissive surface must give its own light')
    }
    check.deepEqual(errors,[])
  },{root:game.export,client:content,content,width:960,height:540,compact})
}
await writeFile(join(folder,'lighting-depth.json'),JSON.stringify({build:game.build,results},null,2))
