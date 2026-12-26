// Normal maps on scenery follow glTF, as on models: X along the texture's
// +U and Y up its image. tests/fixtures/normal-frames.venom lays one
// constant normal map on the flat ground, under a decal and on the face of a
// built-in wall, each laid its own way, and this reads the shading normal
// there.
//   python3 scripts/author.py tests/fixtures/normal-frames.venom --out target/normal-frames --browser
//   node tests/e2e/normal-frames.mjs target/normal-frames
import {strict as check} from 'node:assert'
import {readFile,writeFile} from 'node:fs/promises'
import {join} from 'node:path'
import {fixture} from '../runtime/harness.mjs'

const [folder]=process.argv.slice(2)
const game=JSON.parse(await readFile(join(folder,'author.json')))
const content='app-'+game.build
const [width,height]=[960,540]
const view={eye:[0,7,7],target:[0,0,0],fov:45}
// The map's tilt as stored: 0.3 along +U, 0.15 up the image.
const red=(Math.round(128+127*.3)-128)/127,green=(Math.round(128+127*.15)-128)/127
// Where each place should lean, along two world axes in its plane, and a
// grid of world points on it. The ground and decal run +U along +X and up
// the image along -Z; the wall's face runs +U along +X and up the image up
// the wall.
const grid=(a,b,f)=>Array.from({length:81},(_,k)=>f(a[0]+(a[1]-a[0])*(k%9)/8,b[0]+(b[1]-b[0])*Math.floor(k/9)/8))
const places={
  ground:{axes:[[1,0,0],[0,0,1]],lean:[red,-green],points:grid([-3.8,-2.2],[-.8,.8],(x,z)=>[x,0,z])},
  decal:{axes:[[1,0,0],[0,0,1]],lean:[red,-green],points:grid([2.3,3.7],[-.7,.7],(x,z)=>[x,0,z])},
  wall:{axes:[[1,0,0],[0,1,0]],lean:[red,green],points:grid([-2,2],[.3,1.2],(x,y)=>[x,y,-3.28])},
}
function project(camera,point){
  const sub=(a,b)=>a.map((v,i)=>v-b[i]),dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]
  const unit=a=>a.map(v=>v/Math.hypot(...a))
  const dir=unit(sub(camera.target,camera.eye)),right=unit(cross(dir,[0,1,0])),up=cross(right,dir)
  const v=sub(point,camera.eye),z=dot(v,dir),t=Math.tan(camera.fov*Math.PI/360)
  return [.5+dot(v,right)/(2*z*t*width/height),.5-dot(v,up)/(2*z*t)]
}
async function normals(page,compact){
  return page.evaluate(async({view})=>{
    const c={...view,jitter:false,effects:false,seconds:g.tick()/60,debug:5}
    await draw({...c,cut:true,clearGi:true},1)
    await draw(c,8)
    const report=JSON.parse(r.report())
    const [w,h]=report.internal.slice(2)
    return {w,h,px:Array.from(await r.linearPixels(0,0,w,h))}
  },{view})
}
// The mean angle between where each pixel's normal leans across the
// surface and where the map says it should, and how far it leans.
function read(shot,{axes,lean,points}){
  const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2]
  const want=Math.atan2(lean[1],lean[0])
  let error=0,tilt=0
  for(const p of points){
    const [fx,fy]=project(view,p)
    const k=3*(Math.floor(fy*shot.h)*shot.w+Math.floor(fx*shot.w))
    const n=[0,1,2].map(c=>2*shot.px[k+c]-1)
    const [a,b]=axes.map(axis=>dot(n,axis))
    const d=Math.atan2(b,a)-want
    error+=Math.abs(Math.atan2(Math.sin(d),Math.cos(d)))*180/Math.PI
    tilt+=Math.hypot(a,b)
  }
  return {error:error/points.length,tilt:tilt/points.length}
}
const out={}
for(const compact of [false,true]){
  await fixture(async page=>{
    await page.evaluate(()=>g.advance(10))
    const shot=await normals(page,compact)
    const readings=Object.fromEntries(Object.entries(places).map(([k,p])=>[k,read(shot,p)]))
    out[compact?'compact':'standard']=readings
    console.log(compact?'compact':'standard','normal frames',JSON.stringify(readings,(k,v)=>typeof v==='number'?+v.toFixed(3):v))
    for(const [k,r] of Object.entries(readings)){
      check(r.tilt>.1,`The normal map must tilt the ${k}'s normal`)
      check(r.error<8,`The ${k}'s normal map must lean as glTF reads it, along +U and up the image`)
    }
  },{root:game.export,client:content,content,width,height,compact})
}
await writeFile(join(folder,'normal-frames.json'),JSON.stringify(out,null,1)+'\n')
console.log('Verified normal frames',game.build)
