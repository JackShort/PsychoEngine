// Real pointer, key and menu events against a sealed launch. Every reading
// asserted here comes from the rendered UI or public presentation state.
import {readFileSync} from "node:fs"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
const {exercise}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/plugins/device.mjs")))
const scene=JSON.parse(readFileSync(resolve(process.env.REPORT,"author.json"))).scenario
const rig=!!scene.rig,ramp=!!scene.ramp
await exercise(async({page,menu,phase,capture,key,down,up,click,check,wait,tick,inspect})=>{
 // Accessibility names alone do not prove that a panel fits the viewport.
 const screenWidth=Number(process.env.W||1280),screenHeight=Number(process.env.H||750)
 function bounds(state,id){
  const b=state.ui.semantics.find(v=>v.id===id)?.bounds
  check(b&&b.width>0&&b.height>0&&b.x>=0&&b.y>=0&&b.x+b.width<=screenWidth&&b.y+b.height<=screenHeight,"Visible "+id)
  return b
 }
 const title=bounds(menu,"title"),begin=bounds(menu,"begin"),shortcuts=bounds(menu,"angle-keys")
 check(title.y+title.height<=begin.y&&begin.y+begin.height<=shortcuts.y,"Stacked menu")
 check(begin.height<=72&&title.height<=104,"Compact controls")
 const find=(s,id)=>s.ui.semantics.find(n=>n.id===id)
 const text=(s,id)=>find(s,id)?.name
 const value=(s,id)=>Number.parseFloat(text(s,id))
 const bind=(s,id)=>s.input.bindings.find(k=>k.id===id)?.keys[0]
 const helm=s=>text(s,"helm")
 const view=s=>text(s,"lens")
 check.equal(!!find(menu,"power-keys"),!rig)
 check(text(menu,"steer-keys").includes("Starboard"))
 check(text(menu,"angle-keys").includes("Space"))
 await click("begin");await phase("playing");await tick(15)
 const active=await capture("active")
 check.equal(!!find(active,"grounded"),ramp)
 for(const id of ["port","starboard","ahead","astern"]){
  const enabled=!rig||id==="port"||id==="starboard"
  check.equal(!!bind(active,id),enabled,id+" binding")
  const node=find(active,"lever-"+id)
  check.equal(!!node,enabled,id+" control")
  if(enabled){check(node.interactive);bounds(active,"lever-"+id)}
 }
 bounds(active,"lens")
 const proof={active:active.tick,rig,ramp,view:[view(active)]}
 check(Number.isFinite(value(active,"speed")))
 if(!rig){
  await down("KeyW")
  await wait(s=>value(s,"force")>400,"propulsion")
  await wait(s=>value(s,"speed")>.7,"accelerating")
  const run=await capture("underway")
  proof.thrustN=value(run,"force");proof.speedMps=value(run,"speed")
  await up("KeyW")
 }else{
  await wait(s=>value(s,"force")>1,"sail under load")
  proof.sailN=value(await capture("canvas"),"force")
 }
 await down("KeyD");await wait(s=>helm(s)==="Starboard","keyboard steering")
 await capture("starboard");await up("KeyD")
 await wait(s=>helm(s)==="Centred","released keyboard")
 const {x,y,width,height}=find(await inspect(),"lever-port").bounds
 await page.mouse.move(x+width/2,y+height/2)
 await page.mouse.down()
 await wait(s=>helm(s)==="Port","pointer steering")
 await capture("port")
 await page.mouse.move(1,1);await page.mouse.up()
 await wait(s=>helm(s)==="Centred","release outside control")
 for(const [i,label] of ["Bow","Waterline","Overhead"].entries()){
   if(i===1)await click("lens")
   else await key("Space")
   await wait(s=>view(s)?.includes(label),label)
   proof.view.push(view(await capture(label.toLowerCase())))
 }
 check.equal(new Set(proof.view).size,4)
 await click("pause");await phase("paused")
 await click("controls")
 const i=active.input.bindings.findIndex(b=>b.id==="view")
 await click("remap-"+i);await wait(s=>s.input.listening,"key capture")
 await key("KeyV");await wait(s=>bind(s,"view")==="KeyV","view binding")
 await click("bindings-done");await click("resume");await phase("playing")
 await key("KeyV");await wait(s=>view(s)?.includes("Quarter"),"rebound view")
 const end=await capture("rebound")
 proof.end=end.tick;proof.binding=bind(end,"view")
 check(proof.end>proof.active)
 return proof
})
