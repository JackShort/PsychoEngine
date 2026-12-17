// Replay each sealed game in the public portable player, with no service or graphics device.
import assert from 'node:assert/strict'
import {readFileSync,writeFileSync} from 'node:fs'
import path from 'node:path'
import {pathToFileURL} from 'node:url'
const folder=path.resolve(process.argv[2])
const read=(...parts)=>readFileSync(path.join(folder,...parts))
const trial=JSON.parse(read('trial.json'))
const proof={ticks:trial.cameras.shots.at(-1).end,variants:{}}
let original
for(const [variant,{build,native}] of Object.entries(trial.variants)){
  const receipt=JSON.parse(read(variant,'author.json'))
  const root=path.join(receipt.export,'app-'+build)
  const file=name=>readFileSync(path.join(root,name))
  const {initSync,Game}=await import(pathToFileURL(path.join(root,'player.js')))
  initSync({module:file('player_bg.wasm')})
  const game=new Game(file('world.json').toString(),file('orders.psbc'))
  try{
    for(const command of trial.commands)game.command(JSON.stringify(command))
    const path=[],checks=[],at=native[1].tick
    let snapshot
    for(let t=1;t<=proof.ticks;t++){
      game.advance(1)
      assert.equal(game.tick(),t)
      const play=JSON.parse(game.ledger()).play
      const pose=play.poses.packet
      path.push([...pose.translation,...pose.rotation])
      if(variant==='ocean'){
        const body=play.physics.bodies.packet
        assert.equal(body.body.kind,'kinematic')
        assert.deepEqual(body.pose.translation,pose.translation)
        assert.deepEqual(body.pose.rotation,pose.rotation)
        assert.equal(play.extensions.ocean.channels.sea.tick,t)
      }
      const checkpoint=native.find(n=>n.tick===t)
      if(checkpoint){
        assert.equal(game.digest(),checkpoint.digest)
        checks.push(t)
      }
      if(t===at)snapshot=game.save()
    }
    assert.equal(checks.length,3)
    const end=game.digest()
    game.seek(native[0].tick)
    assert.equal(game.digest(),native[0].digest)
    game.restore(snapshot)
    assert.equal(game.digest(),native[1].digest)
    game.advance(proof.ticks-at)
    assert.equal(game.digest(),end)
    proof.variants[variant]={build,nativeMatches:checks,seek:native[0].tick,restore:at,replay:end}
    if(!original)original=path
    else{
      const worst=(offset,limit)=>Math.max(...path.map((p,t)=>
        Math.max(...p.slice(offset,limit).map((v,k)=>Math.abs(v-original[t][k+offset])))))
      proof.maxTranslationErrorM=worst(0,3)
      proof.maxQuaternionComponentError=worst(3,7)
      assert(proof.maxTranslationErrorM<1e-5 && proof.maxQuaternionComponentError<1e-5,
             'Ocean hull moved away from the control')
    }
  }finally{game.free()}
}
writeFileSync(path.join(folder,'route.json'),JSON.stringify(proof,null,2)+'\n')
console.log('Portable replay matched',Object.keys(proof.variants),proof.ticks,'ticks')
