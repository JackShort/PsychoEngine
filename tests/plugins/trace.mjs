// cargo build -p player --example trace
// node tests/plugins/trace.mjs <sealed app directory> <recording or evidence>
import fs from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
import {spawn} from 'node:child_process'
import readline from 'node:readline'
import {once} from 'node:events'
const [base,route]=process.argv.slice(2)
const client=process.env.CLIENT||base
const {initSync,Game,instantiateGameWasm}=await import(pathToFileURL(path.resolve(client,'player.js')).href)
initSync({module:fs.readFileSync(path.join(client,'player_bg.wasm'))})
const read=name=>fs.readFileSync(path.join(base,name))
const ordersFile=fs.existsSync(path.join(base,'orders.venom'))?'orders.venom':'orders.psbc'
const g=new Game(read('world.json').toString(),read(ordersFile))
const manifest=fs.existsSync(path.join(base,'manifest.json'))?JSON.parse(read('manifest.json')):{}
const guest=typeof manifest.gameWasm==='string'&&manifest.files?.[manifest.gameWasm]
  ?manifest.gameWasm
  :fs.existsSync(path.join(base,'scripts/game.wasm'))?'scripts/game.wasm':null
if(guest){
  const file=path.resolve(base,guest)
  if(!file.startsWith(path.resolve(base)+path.sep))throw Error('game module outside the app')
  g.attachGameWasm(await instantiateGameWasm(fs.readFileSync(file)))
}
const data=JSON.parse(fs.readFileSync(route))
const recording=data.recording||data
g.reset(recording.seed,recording.seat)
for(const command of recording.inputs)g.command(JSON.stringify(command))
const traceBin=process.env.TRACE||'target/release/engine'
const traceArgs=traceBin.endsWith('/engine')||traceBin.endsWith('\\engine.exe')||traceBin.endsWith('/pe')||traceBin.endsWith('\\pe.exe')||traceBin==='pe'||traceBin==='engine'?['__trace',base,route]:[base,route]
const native=spawn(traceBin,traceArgs,{stdio:['ignore','pipe','inherit']})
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
g.free?.()
