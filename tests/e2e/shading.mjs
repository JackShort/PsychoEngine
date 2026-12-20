import {exercise} from '../plugins/device.mjs'
import {material} from './material-depth.mjs'
import {readFile,writeFile} from 'node:fs/promises'
import {createRequire} from 'node:module'
import path from 'node:path'
const {PNG}=createRequire(import.meta.url)(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const families=['standard','clearcoat','glass','skin','hair','fabric','foliage']
const load=async name=>PNG.sync.read(await readFile(path.join(process.env.FRAMES,name+'.png')))
await exercise(async({capture,check,key,tick,wait,phase})=>{
   await key('Enter')
   await phase('playing')
   await tick(110)
   const original=await capture('layers')
   const active=original.metrics.graphics.surfaceFamilies
   check(active,'missing surface counters')
   for(const family of families.slice(1))check.equal(active[family],1)
   await key('Space')
   await tick(original.tick+115)
   await wait(s=>s.metrics.graphics.surfaceFamilies.glass===0,'all standard materials')
   const control=await capture('control')
   const a=await load('layers'), b=await load('control')
   const scale=a.height/(20*Math.tan(Math.PI/9))
   const readings={}
   for(const [i,family] of families.entries()){
     const cx=Math.round(.5*a.width+(i-3)*1.74*scale),cy=Math.round(.5*a.height)
     const radius=Math.floor(scale*.68)
     let total=0, peak=0, count=0,changed=0
     for(let x=-radius;x<radius;x++)for(let y=-radius;y<radius;y++){
        if(x*x+y*y>radius*radius)continue
        const index=4*((cy+y)*a.width+cx+x)
        const delta=[0,1,2].reduce((v,k)=>v+Math.abs(a.data[index+k]-b.data[index+k]),0)/3
        count++;total+=delta;peak=Math.max(peak,delta);changed+=Number(delta>4)
     }
     readings[family]={mean:total/count,peak,count,changed}
   }
   console.log(active,readings)
   check(readings.glass.mean>18,'background must show through glass')
   for(const k of families.slice(1))check(readings[k].changed>50,k+' response missing')
   return {active,control:control.metrics.graphics.surfaceFamilies,readings}
})
// Material depth in the fixture's detail row, out of both stages' view:
// relief maps, anisotropy and the eye family, each against a draw with that
// feature off, in both profiles. See material-depth.mjs.
const author=JSON.parse(await readFile(path.join(process.env.REPORT,'author.json')))
const depth={}
for(const compact of [false,true])depth[compact?'compact':'standard']=await material(author.export,'app-'+author.build,compact)
await writeFile(path.join(process.env.FRAMES??process.env.REPORT+'-device','material-depth.json'),JSON.stringify(depth,null,1)+'\n')
