// Two independent resident worlds. The test follows on-screen prompts, and
// submits real keyboard input to the same portable interface as a player.
import {exercise} from './device.mjs'
await exercise(async({page,menu,capture,check,wait,phase,tick,down,up,key,click})=>{
   const network=[]
   page.context().on('request',r=>{
      const m=new URL(r.url()).pathname.match(/\/levels\/[^/]+\/materials\/(coarse|\d+-\d+)\.mat(?:\.gz)?$/)
      if(m)network.push(m[1])
   })
   await click("begin")
   await phase("playing")
   await tick(17)
   const opening=await capture("wood")
   check.equal(opening.hud.play.level.id,"wood")
   await down("w")
   await wait(s=>s.hud.play.spell&&s.hud.play.grounded,"forest shrine")
   await up("w")
   await down("Space")
   const first=await wait(s=>s.hud.play.task==="Cross the mossy arch","first spell")
   await up("Space")
   const kindled=await capture("kindled")
   await down("Shift")
   await down("w")
   await wait(s=>s.hud.play.distance<9&&s.hud.play.distance>2,"arch approach")
   const approach=await capture("approach")
   await wait(s=>s.hud.play.level.pending,"threshold")
   await up("w")
   await up("Shift")
   await wait(s=>s.hud.play.level.id==="summit"&&s.hud.play.task==="Light the beacon","summit")
   await wait(s=>s.metrics.levels.some(v=>v.phase==="loaded"),"GPU resources committed")
   const summit=await capture("summit")
   await down("w")
   await wait(s=>s.hud.play.spell,"summit beacon")
   await up("w")
   await down("Space")
   await wait(s=>s.hud.play.task==="The beacon burns","second spell")
   await up("Space")
   await capture("dawn")
   await phase("result")
   const final=await capture("returned")
   check.equal(final.hud.outcome.winner,0)
   check.equal(final.hud.play.level.serial,2)
   const levels=final.metrics.levels
   check(!levels.some(v=>v.phase==="retrying"),JSON.stringify(levels))
   const load=levels.find(v=>v.phase==="loaded")
   check.equal(load.to,"summit")
   check.equal(load.at,final.hud.play.level.entered)
   const {terrainLayers,effects}=final.metrics.graphics
   // With a resident world change the first submitted frame must publish
   // fresh scene telemetry, even between regular statistics samples.
   const lighting={}
   if('level' in summit.metrics.graphics){
      const lamp=s=>s.metrics.graphics.lights.find(l=>l.id==="spell-light")
      check.equal(summit.metrics.graphics.level,"summit")
      check(summit.metrics.graphics.tick>=summit.hud.play.level.entered)
      check(summit.metrics.graphics.lights.some(l=>l.id==="beacon-glow"))
      check(!summit.metrics.graphics.lights.some(l=>l.id==="shrine-glow"))
      if(lamp(opening)){
         for(const [key,s] of Object.entries({opening,kindled,approach,summit,final})){
            const source=lamp(s)
            check.equal(source.root,"aura")
            check.equal(source.intensity>0,key!=="opening")
            lighting[key]={frame:s.metrics.graphics.frame,tick:s.metrics.graphics.tick,position:source.position,intensity:source.intensity}
         }
         check(lighting.kindled.position[2]-lighting.approach.position[2]>1)
         check(lighting.summit.position[2]-lighting.final.position[2]>2)
      }
   }
   const reuse=summit.metrics.graphics.inheritedMaterials
   if(Array.isArray(reuse)){
      check.deepEqual(opening.metrics.graphics.inheritedMaterials,[])
      const edge=summit.metrics.graphics.profile==='compact'?256:512
      const moved=reuse.filter(([src,dst,size])=>src!==dst&&size===edge)
      check(moved.length>=5,'Missing shared high resolution material transfers '+JSON.stringify(reuse))
      check.equal(new Set(reuse.map(a=>a[1])).size,reuse.length)
      check(network.includes('coarse'),'No observable level material requests')
      for(const [src,dst,size] of reuse) {
         if(size>=edge)check(!network.includes(dst+'-'+edge),'Duplicate texture request for inherited slot '+dst)
      }
   }
   const cover=terrainLayers.slotsPlusOne[1].slice(1,3)
   check(cover.every(s=>s>0)&&cover[0]!==cover[1])
   check(effects.simulation.observation.evaluated>0)
   check.deepEqual(final.audio.files.slice().sort(),["breeze","foot","resolve","song"])
   check(final.audio.decodedBytes<=24*1024*1024)
   await click("restart")
   await phase("playing")
   const reset=await wait(s=>s.hud.play.level.id==="wood"&&s.hud.play.task==="Find the forest shrine","fresh resident world")
   check.equal(reset.hud.play.level.serial,1)
   return {first:first.tick,levels,lighting,materials:{reuse,network},terrainLayers,observation:effects.simulation.observation,decoded:final.audio.decodedBytes,
        outcome:final.hud.outcome,timing:final.metrics.frameMs,reset:reset.hud.play.level}
})
