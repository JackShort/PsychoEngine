// Time releases against the camera's visible distance to the rim. Alternate
// mouse and keyboard. Scores and rebounds must come from the simulated ball.
import {exercise} from './device.mjs'

await exercise(async({page,capture,check,wait,phase,down,up,click,key,tick,inspect})=>{
 const field=s=>s.hud.play
 const count=(s,i)=>field(s).stats[i].value
 const target=s=>{
   const [x,,z]=field(s).camera.eye
   return Math.round(42+5*(Math.hypot(x/1.09,z-.34)-4.6))
 }
 await click('begin')
 await phase('playing')
 const start=await tick(12)
 await down('a')
 await tick(start.tick+15)
 await up('a')
 const ready=await capture('court')
 check(field(ready).camera.eye[0]<-.25)
 await key('Space')
 const miss=await wait(s=>count(s,1)===1&&field(s).callout,'short attempt')
 check.equal(count(miss,0),0)
 await capture('short')
 const attempts=[]
 for(let i=1;i<8;i++){
   const position=await wait(s=>s.phase==='result'||s.ui.semantics.some(n=>n.id==='timing/text0'),'ball returned')
   if(position.phase==='result')break
   const meter=target(position),mouse=i%2===1
   if(mouse){
     await page.mouse.move(590,419)
     await page.mouse.down()
   }else await down('Space')
   const held=await wait(s=>s.input.trace.some(q=>q.tick>position.tick&&q.levels.shoot),'charging')
   const origin=held.input.trace.findLast(q=>q.levels.shoot).tick
   await page.evaluate(async n=>{
       const {inspect}=await import(document.querySelector('script[type=module]').src)
       const until=performance.now()+5000
       while(inspect().tick<n&&performance.now()<until)await new Promise(requestAnimationFrame)
   },origin+meter-(mouse?3:2))
   if(mouse)await page.mouse.up()
   else await page.keyboard.up('Space')
   const release=await wait(s=>count(s,1)===i+1,'release')
   const free=release.input.trace.findLast(q=>!q.levels.shoot&&q.tick>origin)
   if(i===1)await capture('arc')
   const result=await wait(s=>!!field(s).callout,'rim crossing')
   attempts.push({input:mouse?'mouse':'Space',origin,meter,release:free?.tick,call:field(result).callout,made:count(result,0)})
   if(count(result,0)===1&&attempts.length<3)await capture('basket')
   if(count(result,0)>=5)break
 }
 const end=await phase('result')
 await capture('end')
 check.equal(end.hud.outcome.winner,0,JSON.stringify(attempts))
 check.equal(count(end,0),5)
 await click('restart')
 await phase('playing')
 const again=await tick(2)
 check.equal(count(again,1),0)
 return {first:field(miss).callout,attempts,end:end.tick,outcome:end.hud.outcome,restart:again.tick}
})
