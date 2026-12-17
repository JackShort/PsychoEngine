// Muted browser smoke test of the exported gameplay and replay API.
import {readFileSync} from 'node:fs'
import assert from 'node:assert/strict'
import {observe, openGPU, serve} from './harness.mjs'

const [base,path,mapping]=process.argv.slice(2)
const record=JSON.parse(readFileSync(path,'utf8'))
const hashes=JSON.parse(mapping)
const server=await serve(base,{fixture:true})
let browser
try {
  browser=await openGPU({args:['--mute-audio']})
  const page=await browser.newPage()
  const errors=observe(page)
  await page.goto(server.url)
  const proof=await page.evaluate(async({record,hashes})=>{
    const [{Game,default:init},model,program,bin]=await Promise.all([
      import('./player.js'),
      fetch('./world.json').then(r=>r.text()),
      fetch('./orders.psbc').then(r=>r.arrayBuffer()),
      WebAssembly.compileStreaming(fetch('./player_bg.wasm'))
    ])
    await init({module_or_path:bin})
    const game=new Game(model,new Uint8Array(program))
    const ticks=Object.keys(hashes).map(Number).sort((a,b)=>a-b)
    function verify(t){
      if(game.tick()!==t||game.digest()!==hashes[t])throw Error('Browser differs at tick '+t)
    }
    try {
      game.reset(record.seed,record.seat)
      for(const input of record.inputs)game.command(JSON.stringify(input))
      const checkpoints=[]
      for(const t of ticks){
        game.advance(t-game.tick())
        verify(t)
        checkpoints.push({t,save:game.save(),ledger:game.ledger()})
      }
      const last=checkpoints.pop()
      for(const {t,save,ledger} of checkpoints){
        game.restore(save)
        verify(t)
        if(game.ledger()!==ledger)throw Error('Restored ledger changed')
        game.advance(last.t-t)
        verify(last.t)
        if(game.ledger()!==last.ledger)throw Error('Restored branch diverged')
      }
      return {ticks,restored:checkpoints.length,digest:game.digest()}
    }finally{game.free()}
  },{record,hashes})
  assert.deepEqual(errors,[])
  assert.equal(proof.digest,record.digest)
  console.log(JSON.stringify({...proof,browser:browser.version()}))
}finally{
  await browser?.close()
  await server.close()
}
