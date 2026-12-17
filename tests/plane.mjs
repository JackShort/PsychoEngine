// Pixel assertions on a real WebGPU surface, including the seam between tiles.
import {exercise} from './device.mjs'
await exercise(async({page,wait,click,down,up,check,phase,capture,pointer,tick})=>{
   await click('begin')
   await phase('playing')
   const first=await wait(s=>s.metrics.graphics?.plane?.visible===3&&s.tick>36,'planar pass')
   const {renderer,plane,probes,memory,interface:ui}=first.metrics.graphics
   check.equal(renderer,'planar')
   check.equal(plane.draws,1)
   check.deepEqual(plane.sprites.map(q=>q.id),['swatch','pole','marker'])
   check.equal(plane.culled,1)
   check.equal(plane.hidden,1)
   check.equal(plane.tiles,20)
   check.equal(probes.bytes,0)
   check.equal(ui.draw.dropCount,0)
   check(memory<20000000)
   const bytes=await page.screenshot()
   const pixels=await page.evaluate(async src=>{
     const blob=await (await fetch('data:image/png;base64,'+src)).blob()
     const image=await createImageBitmap(blob)
     const ctx=new OffscreenCanvas(image.width,image.height).getContext('2d',{willReadFrequently:true})
     ctx.drawImage(image,0,0)
     const pixel=(x,y)=>Array.from(ctx.getImageData(x,y,1,1).data).slice(0,3)
     return {bg:pixel(160,230),marker:pixel(496,288),pole:pixel(480,222),swatch:pixel(672,192),tiles:Array.from({length:960},(_,x)=>pixel(x,405))}
   },bytes.toString('base64'))
   check.deepEqual(pixels.bg,[16,24,39])
   check.deepEqual(pixels.marker,[245,213,138])
   check.deepEqual(pixels.pole,[35,100,108])
   check.deepEqual(pixels.swatch,[218,119,67])
   for(let x=0;x<960;x++)check.deepEqual(pixels.tiles[x],Math.floor(x/48)%2?pixels.pole:pixels.swatch,'tile at '+x)
   pixels.tiles=pixels.tiles.length
   const files=await page.evaluate(()=>performance.getEntriesByType('resource').map(e=>e.name))
   check(!files.some(url=>/scenery|\.mesh|coarse\.mat/.test(url)))
   await capture('origin')
   await pointer(672,192)
   const marked=await wait(s=>s.hud.play?.hits===1,'screen to world')
   const point=marked.hud.play.point
   check(Math.hypot(point[0]-4,point[1]-2,point[2])<.001,point)
   await down('d')
   await wait(s=>s.hud.play?.offset>=25,'motion')
   await up('d')
   const settled=await tick(marked.tick+52)
   const dx=settled.hud.play.offset*2
   const moved=await wait(s=>s.metrics.graphics.plane.sprites.find(q=>q.id==='pole')?.at[0]===480-dx,'camera following marker')
   check.deepEqual(moved.metrics.graphics.plane.sprites[2].at,[480,288])
   await capture('tracked')
   return {plane,memory,pixels,point,move:dx,after:moved.metrics.graphics.plane}
})
