// Check the exported engine with both cold destination activation and
// speculative preparation. Keep the visual and gameplay memberships distinct.
import assert from 'node:assert/strict'
import {readFileSync} from 'node:fs'
import {resolve} from 'node:path'
import {pathToFileURL} from 'node:url'

const [base, input]=process.argv.slice(2)
const digests=JSON.parse(input)
const read=name=>readFileSync(resolve(base,name))
const {initSync, Game}=await import(pathToFileURL(resolve(base,'player.js')).href)
initSync({module:read('player_bg.wasm')})
const game=new Game(read('world.json').toString(),read('orders.psbc'))
const marks=[]
try{
  const verify=(g,t)=>{
    assert.equal(g.tick(),t)
    assert.equal(g.digest(),digests[t])
    const east=t>=121&&t<191
    const header=JSON.parse(g.levelHeader())
    assert.equal(header.scene,east?'east':'west')
    const far=['deckR','far','wall']
    assert.deepEqual(header.standins.sort(),east?['deckL']:far)
    assert.deepEqual(header.ids.sort(),['camera','hero','probe',...(east?far:['deckL'])].sort())
    return g.ledger()
  }
  for(const t of [119,121,189,191,240]){
    assert.equal(game.advance(t-game.tick()),t)
    const ledger=verify(game,t)
    marks.push({tick:t,ledger,save:game.save()})
    if(t===119||t===189){
      const next=game.navigationCopy()
      try{
        game.prepareLevel()
        const status=JSON.parse(game.levelStatus())
        assert.equal(status.pending.at,t+2)
        assert.ok(game.ledger()===ledger)
        assert.equal(next.advance(2),t+2)
        verify(next,t+2)
        assert.ok(game.ledger()===ledger)
      }finally{next.free()}
    }
  }
  for(const {tick,ledger,save} of marks.slice(0,-1)){
    game.restore(save)
    assert.ok(verify(game,tick)===ledger)
    game.advance(240-tick)
    assert.ok(verify(game,240)===marks.at(-1).ledger)
  }
  for(const {tick,ledger} of marks){
    game.seek(tick)
    assert.ok(verify(game,tick)===ledger)
  }
  console.log(JSON.stringify({restored:marks.slice(0,-1).map(m=>m.tick),
    seek:marks.map(m=>m.tick),handoffs:2,digest:game.digest()}))
}finally{game.free()}
