// cargo build -p world --features compiler --example trace
// node tests/plugins/trace.mjs <sealed app directory> <recording or evidence>
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {spawn} from 'node:child_process'
import readline from 'node:readline'
import {once} from 'node:events'
const [base,route]=process.argv.slice(2)
const client=process.env.CLIENT||base
const {initSync,Game}=await import(pathToFileURL(path.resolve(client,'player.js')).href)
initSync({module:fs.readFileSync(path.join(client,'player_bg.wasm'))})
const read=name=>fs.readFileSync(path.join(base,name))
const g=new Game(read('world.json').toString(),read('orders.psbc'))
const data=JSON.parse(fs.readFileSync(route))
const recording=data.recording||data
g.reset(recording.seed,recording.seat)
for(const command of recording.inputs)g.command(JSON.stringify(command))
const native=spawn(process.env.TRACE||'target/debug/examples/trace',[base,route],{stdio:['ignore','pipe','inherit']})
const done=once(native,'close')
let failures=0,ticks=0
function walk(a,b,k=''){
  if(Object.is(a,b)||failures>=12)return
  if(a&&typeof a==='object'&&b&&typeof b==='object'){
    for(const key of new Set([...Object.keys(a),...Object.keys(b)]))walk(a[key],b[key],k+'/'+key)
  }else{console.error(ticks,k,a,b);failures++}
}
for await(const line of readline.createInterface({input:native.stdout,crlfDelay:Infinity})){
  if(ticks)g.advance(1)
  const wasm=g.ledger()
  if(wasm!==line&&failures<12){
    const before=failures
    walk(JSON.parse(line),JSON.parse(wasm))
    if(before===failures){
      let i=0
      while(i<line.length && line[i]===wasm[i]) i++
      console.error(ticks,'first byte difference',i,line.slice(i-42,i+50),wasm.slice(i-42,i+50))
      failures++
    }
  }
  ticks++
}
if((await done)[0]!==0||ticks!==recording.ticks+1||failures)process.exitCode=1
console.log('Compared',ticks,'states. Final Wasm digest',g.digest())
