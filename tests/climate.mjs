import {exercise} from './device.mjs'
import {readFile} from 'node:fs/promises'
import path from 'node:path'
await exercise(async({page,capture,check,phase,tick,key,wait})=>{
  await key('Enter')
  await phase('playing')
  const frames=[]
  for(const [target,name] of [[26,'Dry'],[134,'Rain'],[166,'Flash'],[255,'Snow']]){
      await tick(target)
      await wait(s=>s.hud.play.title===name,name,6)
      const image=await capture(name)
      const file=path.join(process.env.FRAMES,name+'.png')
      const light=await page.evaluate(async encoded=>{
          const bytes=Uint8Array.from(atob(encoded),c=>c.charCodeAt(0))
          const bitmap=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
          const tile=new OffscreenCanvas(120,72).getContext('2d',{willReadFrequently:true})
          tile.drawImage(bitmap,0,0,120,72)
          bitmap.close()
          function zone(x,y,w,h){
              const a=tile.getImageData(x,y,w,h).data
              let l=0,r=0,n=0
              for(let i=0;i<a.length;i+=4){
                l+=.2126*a[i]+.7152*a[i+1]+.0722*a[i+2]
                r+=a[i]-a[i+2]
                n++
              }
              return {light:l/n,warmth:r/n}
          }
          return {sky:zone(39,0,43,23),surface:zone(2,59,116,12),near:zone(55,48,10,6)}
      },(await readFile(file)).toString('base64'))
      frames.push({frame:image.metrics.frames,tick:image.tick,fps:image.metrics.frameMs,title:name,
         weather:image.hud.play,light})
  }
  const [dry,rain,flash,snow]=frames
  check.equal(snow.weather.snow,1)
  check.equal(rain.weather.rain,1)
  check.equal(flash.weather.lightning,1)
  check(snow.light.surface.light>dry.light.surface.light+10,JSON.stringify(frames.map(f=>f.light)))
  check(flash.light.sky.light>rain.light.sky.light+3)
  check(dry.light.near.warmth>35,'Foreground sphere should remain red')
  return {frames}
})
