// Go past the 1,024 Wasm handle slots with each kind of result. A ticket
// left in the "taken" state appears closed but never returns to the free list.
import assert from 'node:assert/strict'
import {bindings} from '../runtime/display-player.mjs'

const world = {
  game:{schema:1, id:'opens', name:'Game opens', scene:'main', seed:1,
    rules:'game', terrain:{form:'flat', water:'dry'}, environment:{},
    play:{state:{}, controls:{move:false, actions:[]}}},
  scene:{schema:1, scene:'main', entities:['one','two'].map((id,i)=>({
    id, name:id, components:{Transform:{translation:[i,0,0]}, Driver:{}}
  }))},
  scripts:{game:''}, assets:{}
}
world.scene.entities.push({id:'eye', name:'Eye',
  components:{Transform:{translation:[0,3,8]}, Camera:{target:[0,1,0], fov:50}}})
const accepted = JSON.stringify(world)
world.game.play.sdk = {version:1}
world.game.budgets = {simulation:{sdkSlots:1}}
const rejected = JSON.stringify(world)
for (let i = 0; i < 1025; ++i) {
  const game = new bindings.Game(accepted)
  try {
    assert.throws(()=>new bindings.Game(rejected),/observed 2 scripted slots, limit 1/)
    assert.equal(game.tick(),0)
    if (!(i % 128)) {
      game.advance()
      assert.equal(game.tick(),1)
    }
  } finally {
    game.free()
  }
}
