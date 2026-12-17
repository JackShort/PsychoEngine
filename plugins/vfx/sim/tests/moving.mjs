// Compare the packaged player's fixed ticks under three presentation clocks.
// This is deliberately headless. The viewer cannot write to the simulation.
import fs from "node:fs"
import path from "node:path"
import assert from "node:assert/strict"
import {pathToFileURL} from "node:url"
const [base,...expected]=process.argv.slice(2)
const read=file=>fs.readFileSync(path.resolve(base,file))
const {Game,initSync}=await import(pathToFileURL(path.resolve(base,"player.js")).href)
initSync({module:read("player_bg.wasm")})
const world=read("world.json").toString()
const game=new Game(world,read("orders.psbc"))
const rates=[24,60,120]
const packets=new Map()
try{
  for(const rate of rates){
    game.reset(JSON.parse(world).game.seed,0)
    let save
    for(let frame=1;frame<=rate*3/2;++frame){
      const at=Math.floor(frame*60/rate)
      if(at>game.tick())game.advance(at-game.tick())
      assert.equal(game.tick(),at)
      if(at===0||at%30!==0)continue
      assert.equal(game.digest(),expected[at/30-1])
      const ledger=game.ledger()
      assert(ledger===game.ledger())
      if(at===30)save=game.save()
      const row=JSON.parse(ledger).play.extensions.vfx.channels
      const data=Buffer.from(row.particles.data,"base64")
      assert.equal(data.length,4*Buffer.from(row.extras.data,"base64").length)
      if(packets.has(at))assert.deepEqual(data,packets.get(at))
      packets.set(at,data)
      const instances=new Set()
      for(let off=0;off<data.length;off+=64){
        const flags=data.readUInt32LE(off+56)
        assert.equal(flags&255,4)
        instances.add((flags>>>24)&15)
      }
      assert.equal(instances.size,3)
    }
    const final=game.ledger()
    game.restore(save)
    assert.equal(game.tick(),30)
    game.advance(60)
    assert(final===game.ledger())
  }
  console.log(JSON.stringify({case:"movingExport",rates,restore:30,digests:expected,rows:[...packets].map(([tick,b])=>[tick,b.length/64])}))
}finally{game.free()}

