// Exercise the real game HUD and keyboard in the sealed player.
import {pathToFileURL} from 'node:url'
import {resolve} from 'node:path'
const {exercise}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,'tests/plugins/device.mjs')))
await exercise(async({capture,click,phase,wait,tick,key,check})=>{
 const text=(s,id)=>s.ui.semantics.find(n=>n.id===id)?.name
 await click('begin')
 await phase('playing')
 await tick(28)
 const active=await capture('active')
 check(!!text(active,'reading')&&!!text(active,'tick'))
 await key('c')
 await wait(s=>text(s,'lens')?.toLowerCase()==='detail')
 await key('f')
 await tick(active.tick+28)
 const detail=await capture('detail')
 return {active:text(active,'phase'),detail:text(detail,'phase'),lens:text(detail,'lens')}
})
