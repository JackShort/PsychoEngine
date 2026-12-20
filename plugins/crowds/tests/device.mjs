// Drive the sealed player through rendered controls, keyboard and pointer.
import {resolve} from "node:path"
import {readFileSync} from "node:fs"
import {pathToFileURL} from "node:url"
const {exercise}=await import(pathToFileURL(resolve(process.env.ENGINE_HOME,"tests/plugins/device.mjs")))
const spec=JSON.parse(readFileSync(resolve(process.env.REPORT,"author.json"))).scenario
const gate=Boolean(spec.groups[0]?.gate||spec.scene==="arena"||spec.logical)
const holds=Boolean(spec.groups.length||spec.logical)
await exercise(async({menu,capture,key,wait,tick,click,check,phase,inspect})=>{
 // Accessibility names alone do not prove that a panel fits the viewport.
 const width=Number(process.env.W||1280),height=Number(process.env.H||750)
 function bounds(state,id){
  const b=state.ui.semantics.find(v=>v.id===id)?.bounds
  check(b&&b.width>0&&b.height>0&&b.x>=0&&b.y>=0&&b.x+b.width<=width&&b.y+b.height<=height,"Visible "+id)
  return b
 }
 const title=bounds(menu,"title"),begin=bounds(menu,"begin"),shortcuts=bounds(menu,"legend")
 check(title.y+title.height<=begin.y&&begin.y+begin.height<=shortcuts.y,"Stacked menu")
 check(begin.height<=72&&title.height<=104,"Compact controls")
 const node=(s,id)=>s.ui?.semantics.find(n=>n.id===id)
 const text=(s,id)=>node(s,id)?.name
 const bind=(s,id)=>s.input.bindings.find(k=>k.id===id)?.keys[0]
 const legend=text(menu,"legend")
 check.equal(legend.includes("gate"),gate)
 check.equal(legend.includes("hold"),holds)
 check(legend.includes("camera"))
 await click("begin");await phase("playing");await tick(18)
 const active=await capture("active")
 const status=s=>text(s,"status")
 for(const [id,enabled] of [["gate",gate],["hold",holds],["view",true]]){
   const b=node(active,"action-"+id)
   check.equal(!!b,enabled,id+" visibility")
   check.equal(!!bind(active,id),enabled,id+" binding")
   if(enabled){check(b.interactive);bounds(active,"action-"+id)}
 }
 const book={active:active.tick,census:text(active,"count"),gate,holds,legend}
 if(holds){
  await key(bind(active,"hold"))
  await wait(s=>status(s)==="Holding","hold")
  book.holding=(await capture("holding")).tick
 }
 const seen=[active.camera.eye]
 const next=async(label)=>{
  const t=(await inspect()).tick
  await tick(t+6)
  const row=await capture(label)
  check(!status(row)?.startsWith("Issue"))
  seen.push(row.camera.eye)
  return row
 }
 await click("action-view");await next("profile")
 await key(bind(active,"view"));await next("alternate")
 if(spec.scene==="walkers")check.equal(new Set(seen.map(v=>v.join(","))).size,3)
 book.views=seen
 if(holds){
  await click("action-hold");await wait(s=>status(s)!=="Holding","continue")
 }
 if(gate){
  if(spec.scene==="arena")await tick(223)
  if(spec.logical)await tick(spec.scene==="junction"?390:161)
  await key(bind(active,"gate"))
  await wait(s=>status(s)==="Closed","closed")
  book.closed=(await capture("closed")).tick
  await click("action-gate");await wait(s=>status(s)!=="Closed","open")
  book.reopened=(await capture("passage")).tick
 }
 await click("pause");await phase("paused")
 await click("controls")
 const i=active.input.bindings.findIndex(b=>b.id==="view")
 await click("remap-"+i)
 await wait(s=>s.input.listening,"key capture")
 await key("KeyV");await wait(s=>bind(s,"view")==="KeyV","new binding")
 await click("bindings-done");await click("resume");await phase("playing")
 const changed=await capture("changed")
 check(text(changed,"action-view")?.includes("V"),"Visible shortcut follows binding")
 await key("KeyV")
 await tick(changed.tick+10)
 const final=await capture("rebound")
 if(spec.scene==="walkers")check.deepEqual(final.camera.eye,active.camera.eye)
 book.bound=bind(final,"view")
 book.last=final.tick
 check(book.last>book.active)
 return book
})
