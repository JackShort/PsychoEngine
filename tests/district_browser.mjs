// Read real frames from the sealed WebGPU player. The host exports no editor or capture overlay.
import {mkdir} from 'node:fs/promises'
import {join} from 'node:path'
import assert from 'node:assert/strict'
import {serve,openGPU,delay} from './harness.mjs'

const host=await serve(process.argv[2])
const report=process.argv[3]
const errors=[]
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage({viewport:{width:1216,height:760}})
  page.on('pageerror',e=>errors.push(e.message))
  page.on('crash',()=>errors.push('page crashed'))
  page.on('console',m=>{if(m.type()==='error')errors.push(m.text())})
  await page.goto(host.url)
  await page.evaluate(async()=>{
    const main=document.querySelector('script[type=module]').src
    window.readGame=(await import(main)).inspect
  })
  const wait=async(check,label)=>{
    const stop=performance.now()+45000
    let state
    do{
      state=await page.evaluate(()=>window.readGame())
      if(state.failure||errors.length)throw Error(state.failure||errors[0])
      if(check(state))return state
      await delay(40)
    }while(performance.now()<stop)
    throw Error('Timeout '+label+' '+JSON.stringify([state.phase,state.tick,state.hud?.play]))
  }
  const first=await wait(s=>s.phase==='menu'&&s.metrics.frames>=3||s.phase==='playing','loading')
  if(first.phase==='menu')await page.keyboard.press('Enter')
  const shot=await wait(s=>s.phase==='playing'&&s.tick>=30,'world')
  if(report)await mkdir(report,{recursive:true})
  const image=await page.screenshot({type:'png',path:report?join(report,'district.png'):undefined})
  const stats=await page.evaluate(async bytes=>{
    const frame=await createImageBitmap(new Blob([bytes],{type:'image/png'}))
    const {width:w,height:h}=frame
    const ctx=new OffscreenCanvas(w,h).getContext('2d')
    ctx.drawImage(frame,0,0)
    frame.close()
    const pixels=ctx.getImageData(w*.1,h*.12,w*.8,h*.76).data
    let green=0,red=0,blue=0,light=0,dark=0
    const colors=new Set()
    for(let i=0;i<pixels.length;i+=4){
      const r=pixels[i],g=pixels[i+1],b=pixels[i+2]
      if(g>r+10&&g>b+16)green++
      if(r>g+25&&r>b+25)red++
      if(b>r+10&&b>g+3)blue++
      if(g>177&&r>187)light++
      if(r<64&&g<64&&b<64)dark++
      colors.add((r>>3)*1024+(g>>3)*32+(b>>3))
    }
    return {green,red,blue,light,dark,colors:colors.size}
  },new Uint8Array(image))
  assert.ok(stats.colors>300&&stats.green>12000&&stats.red>4000&&stats.blue>3000,JSON.stringify(stats))
  await page.close()
  assert.deepEqual(errors,[])
  console.log(JSON.stringify({tick:shot.tick,...stats}))
}finally{
  await browser?.close()
  await host.close()
}
