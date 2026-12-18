// Build a light-transfer texture in the opening lens's coordinate system.
// Upper half stores RGB gains relative to the native engine BRDF. Lower half
// stores positive differential radiance from the emergency light alone.
import {createRequire} from 'node:module'
import {resolve} from 'node:path'
const sharp=createRequire(import.meta.url)(resolve(process.env.NODE_LIB,'sharp'))
const dir=resolve('target/bunker/transport')
const width=2048,height=1024
async function rgb(name){
  return sharp(resolve(dir,name+'.png')).removeAlpha().resize(width,height,{fit:'fill'}).raw().toBuffer()
}
const [base,idle,on]=await Promise.all(['native','idle','pulse'].map(rgb))
const atlas=Buffer.alloc(2*idle.length)
const linear=Array.from({length:256},(_,n)=>n<=10?n/3294.6:((n/255+.055)/1.055)**2.4)
const encode=value=>Math.min(255,Math.round(255*Math.sqrt(Math.max(0,value))))
for(let i=0;i<idle.length;i++){
  const incident=linear[idle[i]]
  // Regularize black pixels and clamp specular outliers to stabilize silhouettes
  // across streaming levels, subpixel jitter and browser sizes.
  const response=Math.sqrt(.025+Math.min(.34,linear[base[i]]))
  atlas[i]=encode(incident/(response*5))
  atlas[idle.length+i]=encode(linear[on[i]]-incident)
}
await sharp(atlas,{raw:{width,height:2*height,channels:3}}).png().toFile(resolve(dir,'relight.png'))
