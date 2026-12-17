// Full exported match, with player input and judgements on public gameplay data.
import {exercise} from './device.mjs'
await exercise(async({page,inspect,wait,phase,tick,capture,key,down,up,click,pointer,check})=>{
 const sides=['oak','sun','river','thorn'],records=[]
 const checkRosters=s=>{
   check.deepEqual(s.hud.armies.map(a=>[a.active,a.foot,a.riders,a.crew]),Array(4).fill([50,36,10,4]))
   check.equal(s.hud.groups.length,24)
   check.equal(new Set(s.hud.groups.map(q=>q.id)).size,24)
 }
 if(process.env.DRAW){
   await click('watch')
   const result=await phase('result')
   check.equal(result.hud.outcome.reason,'draw')
   check.equal(result.hud.outcome.winner,null)
   check.deepEqual(result.hud.outcome.active,[50,50,50,50])
   await capture('draw')
   await click('restart')
   await phase('playing')
   const again=await phase('result')
   check.deepEqual(again.hud.outcome,result.hud.outcome)
   return {fixture:'authored time limit',outcome:result.hud.outcome}
 }
 for(let seat=0;seat<4;seat++){
   const name=sides[seat]
   await click('choose-'+name)
   await wait(s=>s.ui.semantics.find(n=>n.id==='begin')?.name==='Lead '+name[0].toUpperCase()+name.slice(1))
   await click('begin')
   await phase('playing')
   const initial=await tick(8)
   checkRosters(initial)
   check.equal(initial.hud.seat,seat)
   const owned=initial.hud.groups.flatMap((q,i)=>q.t===seat?[i]:[])
   check.equal(owned.length,6)
   const next=async(fn,accepted=true)=>{
     const previous=(await inspect()).hud.receipt?.id
     await fn()
     const s=await wait(s=>s.hud.receipt?.id&&s.hud.receipt.id!==previous,'order receipt')
     check.equal(s.hud.receipt.accepted,accepted,JSON.stringify(s.hud.receipt))
     check(s.hud.receipt.groups.every(j=>owned.includes(j)))
     return s
   }
   await key('1')
   await wait(s=>s.ui.semantics.some(n=>n.id==='hint'&&n.name.includes('12 present')),'selected a group')
   const prior=(await inspect()).tick
   await page.waitForTimeout(180)
   const advanced=await next(()=>key('g'))
   check(advanced.hud.receipt.tick>prior+3)
   check.deepEqual(advanced.hud.receipt.groups,[owned[0]])
   const at=i=>i.hud.groups[owned[0]]
   check.equal(at(advanced).goal.action,'advance')
   const {width,height}=page.viewportSize()
   await down('Shift')
   const queued=await next(()=>pointer(width*.5,height*.5))
   await up('Shift')
   check.equal(at(queued).queue,1,JSON.stringify(at(queued)))
   const held=await next(()=>key('h'))
   check.equal(at(held).queue,0)
   check.equal(at(held).goal.action,'hold')
   const rally=await next(()=>key('r'))
   const denied=await next(()=>key('r'),false)
   check.equal(denied.hud.receipt.reason,'cooldown')
   check.equal(at(denied).goal.action,'hold')
   await capture(name)
   records.push({seat,owned,delayedFrom:prior,accepted:advanced.hud.receipt,queue:at(queued).queue,
       cancelled:at(held).goal,rally:rally.hud.receipt,rejected:denied.hud.receipt})
   await key('Escape')
   await phase('paused')
   await click('menu')
   await phase('menu')
 }
 await click('watch')
 await phase('playing')
 checkRosters(await tick(12))
 let current=await inspect()
 const deadline=Date.now()+640000
 while(current.phase==='playing'&&Date.now()<deadline){
    await page.waitForTimeout(500)
    current=await inspect()
    check.equal(current.hud.groups.length,24)
    check.deepEqual(current.errors,[])
 }
 const result=await phase('result')
 const outcome=result.hud.outcome
 check(outcome.winner!=null&&outcome.reason!=='draw',JSON.stringify(outcome))
 check.equal(outcome.tick,result.tick)
 check.equal(outcome.active.filter(n=>n>0).length,1)
 await capture('winner')
 await click('restart')
 await phase('playing')
 const reset=await tick(12)
 checkRosters(reset)
 check.equal(reset.hud.seat,255)
 check.equal(reset.hud.outcome,null)
 check(reset.tick<outcome.tick)
 await capture('restart')
 return {records,outcome,restarted:reset.tick}
})
