import {exercise} from './device.mjs'
import {readFile} from 'node:fs/promises'
import path from 'node:path'
await exercise(async({page,tick,phase,key,capture,check,wait})=>{
   await key('Enter')
   await phase('playing')
   await tick(65)
   await wait(s=>s.metrics.graphics?.programs?.enabled,'render graph')
   const state=await capture('filtered')
   const {internal,programs}=state.metrics.graphics
   check.equal(programs.scratchBytes,internal[0]*internal[1]*16)
   check.equal(programs.overBudget,false)
   check.deepEqual(programs.stages.map(s=>s.id),['bands','edges','composite'])
   for(const row of programs.stages.slice(1)){
      check(row.executing)
      check(row.timing.gpuMs>=0&&row.timing.gpuMs!==null||row.timing.reason)
   }
   const image=await readFile(path.join(process.env.FRAMES,'filtered.png'))
   const pixels=await page.evaluate(async src=>{
     const bitmap=await createImageBitmap(new Blob([Uint8Array.from(atob(src),x=>x.charCodeAt(0))],{type:'image/png'}))
     const c=new OffscreenCanvas(bitmap.width,bitmap.height).getContext('2d')
     c.drawImage(bitmap,0,0)
     const im=c.getImageData(0,0,bitmap.width,bitmap.height).data
     let cyan=0,gray=0,cyanRows=0,last=0
     for(let i=0;i<im.length;i+=4){
        const row=Math.floor(i/4/bitmap.width)
        if(im[i+1]-im[i]>48&&im[i+2]-im[i]>48){
            cyan++
            if(row!==last)cyanRows++
            last=row
        }
        if(im[i]>15&&Math.abs(im[i]-im[i+1])<7&&Math.abs(im[i+2]-im[i])<8)gray++
     }
     return {cyan,gray,cyanRows}
   },image.toString('base64'))
   console.log(pixels,programs.stages.map(s=>s.timing))
   check(pixels.cyan>3000&&pixels.gray>110000&&pixels.cyanRows>140,JSON.stringify(pixels))
   return {programs,pixels,internal}
})
