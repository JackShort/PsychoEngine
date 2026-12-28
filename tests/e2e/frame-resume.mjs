// Pass the app directory of a threaded web export with live controls.
import { openGPU, serve } from '../runtime/harness.mjs'
import assert from 'node:assert/strict'
import { basename, dirname, resolve } from 'node:path'
import { readFileSync } from 'node:fs'
const root = resolve(process.argv[2])
const app = basename(root)
// Exercise the actual Worker, Wasm and save code. The recovery route
// reports the authoritative game even when its picture precedes a batch.
const script = readFileSync(resolve(root, 'player.js'), 'utf8')
assert.match(script, /export class PendingTick/)
const server = await serve(dirname(root), { fixture: true })
let browser
try {
  browser = await openGPU()
  const page = await browser.newPage()
  const errors = []
  page.on('pageerror', e => errors.push(e.message))
  page.on('console', m => { if (m.type()==='error') errors.push(m.text()) })
  await page.goto(server.url)
  const result = await page.evaluate(async app => {
    const worker = new Worker('./'+app+'/runtime.mjs',{type:'module'})
    const width=480,height=270
    const canvas=document.querySelector('canvas').transferControlToOffscreen()
    Object.assign(canvas, {width,height})
    const send=(type,message,transfer=[])=>new Promise((accept,reject)=>{
      const timer=setTimeout(()=>reject(new Error('timeout '+message.op)),45000)
      const fail=e=>{clearTimeout(timer);reject(e)}
      worker.onerror=e=>fail(new Error(e.message))
      worker.onmessage=({data})=>{
        if(['error','invalid','skip'].includes(data.type))fail(new Error(data.reason||JSON.stringify(data)))
        if(data.type===type){clearTimeout(timer);accept(data)}
      }
      worker.postMessage(message,transfer)
    })
    let sequence=0
    const frame=(ticks,input={})=>send('frame',{op:'frame',sequence:++sequence,width,height,scale:1,speed:1,
      elapsed:ticks/60,input})
    const snapshot=()=>send('snapshot',{op:'save',id:'recovery'})
    try{
      await send('ready',{op:'init',width,height,scale:1,quality:'compact',build:app.slice(4),canvas},[canvas])
      await frame(0)
      await snapshot()
      const points=[]
      for(const count of [1,4,.5,.5,2,1,2,60,1,1,30]){
        await new Promise(requestAnimationFrame)
        const shown=await frame(count)
        const saved=await snapshot()
        points.push([shown.tick,saved.tick,saved.hud.tick,JSON.parse(saved.record).ticks])
      }
      // Do several ticks of work per requested picture. Exclude the
      // initial queue fill, then bound residual debt by the queue depth.
      const rates=[]
      for(const count of [2,3]){
        const ticks=[]
        for(let i=0;i<60;i++){
          await new Promise(requestAnimationFrame)
          ticks.push((await frame(count)).tick)
        }
        rates.push({count,advanced:ticks.at(-1)-ticks[9],due:count*50})
      }
      return {points,rates}
    }finally{worker.terminate()}
  },app)
  assert.deepEqual(errors,[])
  console.log(JSON.stringify(result))
  const expected=[1,5,5,6,8,9,11,25,26,27,41]
  for(const position of [1,2,3])assert.deepEqual(result.points.map(row=>row[position]),expected)
  for(const {advanced,due} of result.rates)assert.ok(Math.abs(advanced-due)<=4,'unpaid ticks '+(due-advanced))
}finally{
  await browser?.close()
  await server.close()
}
