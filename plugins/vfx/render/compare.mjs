// Matched-camera analysis. Changed display pixels include post-processing
// influence, and do not equal overdraw, area or raw geometric coverage.
import {strict as check} from 'node:assert'
import {createRequire} from 'node:module'
import {readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
const require=createRequire(import.meta.url)
const {PNG}=require(process.env.NODE_LIB?path.join(process.env.NODE_LIB,'pngjs'):'pngjs')
const [control,subject]=process.argv.slice(2)
const inputs=async name=>JSON.parse(await readFile(path.join(name,'inputs.json')))
const [baseArgs,currentArgs]=await Promise.all([inputs(control),inputs(subject)])
check.deepEqual(baseArgs.rooms,currentArgs.rooms)
const chambers=!!currentArgs.rooms
const out={control,subject,threshold:8,unit:'display RGB8, maximum absolute channel change',
           caveat:'Includes tone mapping and any post effects. Not fragment overdraw.'}
for(const profile of ['standard','compact']){
  const folder=name=>path.join(name,profile)
  const read=async name=>JSON.parse(await readFile(path.join(folder(name),chambers?'chambers.json':'proof.json')))
  const [a,b]=await Promise.all([read(control),read(subject)])
  check.equal(a.inputs.count,0)
  const result={control:a.build,subject:b.build,views:{}}
  const aa=chambers?a.views:a,bb=chambers?b.views:b
  for(const view of chambers?Object.keys(currentArgs.rooms):['near','middle','far']){
    check.deepEqual(aa[view].camera,bb[view].camera)
    check.deepEqual(aa[view].size,bb[view].size)
    check.equal(aa[view].tick,bb[view].tick)
    const grab=async name=>PNG.sync.read(await readFile(path.join(folder(name),view+'.png')))
    const [empty,test]=await Promise.all([grab(control),grab(subject)])
    const {width,height,data}=test
    check.equal(empty.width,width)
    check.equal(empty.height,height)
    const rows=[],histogram=new Uint32Array(256)
    let changed=0,nearWhite=0,peak=0,x0=width,y0=height,x1=-1,y1=-1
    for(let y=0;y<height;y++){
      const runs=[]
      let start=null
      for(let x=0;x<width;x++){
        const p=4*(x+y*width)
        const change=Math.max(Math.abs(data[p]-empty.data[p]),Math.abs(data[p+1]-empty.data[p+1]),
                              Math.abs(data[p+2]-empty.data[p+2]))
        if(change>=out.threshold){
          if(start===null)start=x
          changed++
          peak=Math.max(peak,change)
          if(Math.min(data[p],data[p+1],data[p+2])>=240)nearWhite++
          histogram[Math.round(.2126*data[p]+.7152*data[p+1]+.0722*data[p+2])]++
          x0=Math.min(x0,x);x1=Math.max(x1,x);y0=Math.min(y0,y);y1=Math.max(y1,y)
        }else if(start!==null){runs.push(start,x-start);start=null}
      }
      if(start!==null)runs.push(start,width-start)
      if(runs.length)rows.push([y,...runs])
    }
    if(view==='blank'){
      check.equal(changed,0,'unexpected contamination at the control camera')
      result.views[view]={width,height,changed,peak}
      continue
    }
    check.ok(changed>0,'expected visible effect in '+profile+' '+view)
    const quantile=q=>{let n=0;return histogram.findIndex(h=>(n+=h)>=changed*q)}
    const measured={width,height,bounds:[x0,y0,x1,y1],changed,peak,nearWhite,
                    lumaP10:quantile(.1),lumaP50:quantile(.5),lumaP90:quantile(.9),
                    estimatedQuadPixels:bb[view].counters[12]}
    result.views[view]=measured
    console.log(profile,view,measured)
    await writeFile(path.join(folder(subject),view+'-mask.json'),
                    JSON.stringify({width,height,encoding:'each row [y,x0,length0,x1,length1,...]',rows}))
  }
  out[profile]=result
}
await writeFile(path.join(subject,'compare.json'),JSON.stringify(out,null,2))
