// Compare the unmodified export's WebAssembly game with the headless run.
// The entire comparison runs on local loopback with the browser muted.
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync} from 'node:fs'
import {resolve,join} from 'node:path'
import {openGPU,observe,serve} from './harness.mjs'

const folder=resolve(process.argv[2])
const receipt=JSON.parse(readFileSync(join(folder,'controller.json'),'utf8'))
const exported=join(folder,'game/.engine/builds',receipt.build)
const browser=await openGPU({args:['--mute-audio']})
try{
  const server=await serve(exported,{fixture:true})
  const page=await browser.newPage()
  const errors=observe(page)
  try {
    await page.goto(server.url)
    const stats=await page.evaluate(async({client,digests,packets})=>{
      const get=async file=>{
        const r=await fetch('./'+client+'/'+file)
        if(!r.ok)throw Error(file+': '+r.status)
        return r
      }
      const [{Game,default:init},world,code,bin]=await Promise.all([
        import('./'+client+'/player.js'),get('world.json').then(r=>r.text()),
        get('orders.psbc').then(r=>r.arrayBuffer()),get('player_bg.wasm').then(r=>r.arrayBuffer())
      ])
      await init({module_or_path:await WebAssembly.compile(bin)})
      const game=new Game(world,new Uint8Array(code))
      const checks=[]
      let channels=0

      const ensure=(ok,msg)=>{if(!ok)throw Error(msg+' at tick '+game.tick())}
      const compare=tick=>{
        ensure(game.tick()===tick,'wrong tick')
        ensure(game.digest()===digests[tick],'native digest mismatch')
        const play=JSON.parse(game.ledger()).play
        const packet=play.extensions.probe.channels.proof
        ensure(packet.tick===tick,'stale guest packet')
        const bytes=Uint8Array.from(atob(packet.data),v=>v.charCodeAt(0))
        const view=new DataView(bytes.buffer)
        ensure(bytes.length===176,'guest packet size')
        if(tick<=packets.length){
          ensure(packets[tick-1].every((word,i)=>word===view.getUint32(i*4,true)),'raw ABI channel')
          channels++
        }
        if(tick>1)ensure(JSON.stringify(play.state.last)===JSON.stringify(packets[tick-2]),'script query')
        checks.push(tick)
      }
      try{
        game.reset(JSON.parse(world).game.seed,0)
        let checkpoint
        for(let tick=1;tick<=12;tick++){
          game.advance(1)
          compare(tick)
          if(tick===3)checkpoint=game.save()
        }
        game.restore(checkpoint)
        compare(3)
        game.advance(9)
        compare(12)
        game.seek(2)
        compare(2)
        game.advance(10)
        compare(12)
        return {checks,channels,matches:true}
      }finally{game.free()}
    },receipt)

    assert.deepEqual(errors,[])
    const report={browser:browser.version(),build:receipt.build,playerSha256:receipt.playerSha256,...stats}
    writeFileSync(join(folder,'controller-browser.json'),JSON.stringify(report,null,2)+'\n')
    console.log(JSON.stringify(report))
  }finally{await page.close();await server.close()}
}finally{await browser.close()}
