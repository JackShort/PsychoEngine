// @use play
// Hold events use the same named axes as a keyboard or gamepad. A canceled
// pointer must release its axis before the frame commits.
function handle(e,s,u){
 // Bindings are present on the menu and pause panels. Keep their current
 // key names when the player sends compact views during play.
 if(u.game.input?.bindings){
  s.shortcuts={}
  for(const b of u.game.input.bindings)s.shortcuts[b.id]=b.keys[0]||"—"
 }
 if(e.action==="angle"&&u.game.phase==="playing")emit("view")
 else options(e,s,u)
}
function code(v,id){
 const key=v.game.input?.bindings?.find(k=>k.id===id)?.keys[0]||v.state.shortcuts?.[id]
 return key?.replace("Key","").replace("Digit","").replace("Arrow","")||"—"
}
function Lever(p,v){
 return <button id={"lever-"+p.action} class={p.on?"lever engaged":"lever"}
   value={p.action} onPointerDown="hold" onPointerUp="release" onCancel="release">
   <text class="symbol">{code(v,p.action)}</text><text>{p.children}</text>
 </button>
}
function view(v){
 const s=v.game.state
 if(v.game.phase==="menu")return <screen id="launch" class="landing">
   <panel class="brief">
    <panel class="stripe"/>
    <text class="eyebrow">MOTOR   /   SEA TRIAL</text>
    <heading id="title">{v.game.title}</heading>
    <text class="summary">Build speed, then turn across the current. Watch the boat’s speed and thrust change as you steer.</text>
    <panel class="buttons"><Key id="begin" main>Cast off</Key>{v.game.hasSave&&<Key id="load">Continue</Key>}</panel>
    <text id="power-keys" class="keys">{code(v,"ahead")+"  Ahead      "+code(v,"astern")+"  Astern"}</text>
    <text id="steer-keys" class="keys">{code(v,"port")+"  Port       "+code(v,"starboard")+"  Starboard"}</text>
    <text id="angle-keys" class="keys">{code(v,"view")+"  Change view"}</text>
   </panel>
 </screen>
 const velocity=s.velocity||[0,0,0]
 const speed=Math.round(100*Math.sqrt(velocity[0]*velocity[0]+velocity[2]*velocity[2]))/100
 const force=Math.round(s.thrust||0)
 const camera=["Quarter","Bow","Waterline","Overhead"][s.view]
 return <><screen id="instruments">
  <panel class="readings">
   <panel class="value"><text class="caption-sm">Speed</text><text id="speed" class="digits">{speed+" m/s"}</text></panel>
   <panel class="value"><text class="caption-sm">Thrust</text><text id="force" class="digits">{force+" N"}</text></panel>
   <panel class="value"><text class="caption-sm">Helm</text><text id="helm" class="digits">{s.helm>0?"Starboard":s.helm<0?"Port":"Centred"}</text></panel>
  </panel>
  {v.game.phase==="playing"&&<panel class="helm">
    <Lever action="ahead" on={s.throttle>0}>Ahead</Lever>
    <Lever action="astern" on={s.throttle<0}>Astern</Lever>
    <Lever action="port" on={s.helm<0}>Port</Lever>
    <Lever action="starboard" on={s.helm>0}>Starboard</Lever>
    <button id="lens" aria-label={"Change view   "+camera} class="lever" onPress="angle">
      <text class="symbol">{code(v,"view")}</text><text>{"View  /  "+camera}</text>
    </button>
  </panel>}
 </screen><Overlay/></>
}
