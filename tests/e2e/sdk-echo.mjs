import {exercise} from '../plugins/device.mjs'
await exercise(async({capture,check,phase,tick,key,down,up,wait})=>{
  await key('Enter')
  await phase('playing')
  await tick(12)
  await down('Space')
  const lit=await wait(s=>s.ui.semantics.some(n=>n.id==='prompt'&&n.name.includes('Recording')),'recording')
  await tick(lit.tick+9)
  await down('d')
  await wait(s=>s.ui.semantics.filter(n=>n.name==='You').length===0,'left switch released')
  await wait(s=>s.ui.semantics.some(n=>n.name==='You'),'right switch engaged')
  await up('d')
  await up('Space')
  const moving=await wait(s=>s.audio.history.some(e=>e.cue==='release'),'echo released')
  // The match ends about 30 ticks later. On a busy computer the picture takes longer than that.
  check.equal(moving.phase,'playing')
  await capture('moving')
  await phase('result')
  const result=await capture('result')
  check.equal(result.hud.outcome?.winner,0)
  check(result.audio.history.some(e=>e.cue==='gate'),JSON.stringify(result.audio.history))
  return {tick:result.tick,objective:result.hud.outcome,history:result.audio.history}
})
