// @use play
function handle(e,s,u){
 // Bindings are present on the menu and pause panels. Keep their current
 // key names when the player sends compact views during play.
 if(u.game.input?.bindings){
  s.shortcuts={}
  for(const b of u.game.input.bindings)s.shortcuts[b.id]=b.keys[0]||"—"
 }
 if(e.action==="pulse"&&u.game.phase==="playing")emit(e.value)
 else options(e,s,u)
}
function binding(v,id){
 const key=v.game.input?.bindings?.find(k=>k.id===id)?.keys[0]||v.state.shortcuts?.[id]
 return key?.replace("Key","").replace("Digit","").replace("Arrow","")||"—"
}
function Cue(p,v){
 return <button id={"action-"+p.id} class="cue" value={p.id} onPress="pulse">
   <text class="symbol">{binding(v,p.id)}</text><text>{p.children}</text>
 </button>
}
function view(v){
 const s=v.game.state
 if(v.game.phase==="menu")return <screen id="menu" class="landing">
   <panel class="paper">
    <text class="upper">OUTER   /   CROWDS</text>
    <heading id="title">{v.game.title}</heading>
    <text class="summary">{v.game.description}</text>
    <panel class="options"><Key id="begin" main>Begin</Key>{v.game.hasSave&&<Key id="load">Continue</Key>}</panel>
    <text id="legend" class="manual">{(s.canGate?binding(v,"gate")+"  gate    ":"")+
      (s.canHold?binding(v,"hold")+"  hold    ":"")+binding(v,"view")+"  camera"}</text>
   </panel>
 </screen>
 return <><screen id="population">
   <panel class="meter">
    <text class="upper">{v.game.title}</text>
    <text id="count">{s.ambient&&!s.canHold?s.ambient:s.arrived+" / "+s.active}</text>
    <text id="status">{s.rejected?"Issue "+s.firstFailure[1]:s.hold?"Holding":s.closed?"Closed":s.junction?s.occupancy+" crossing  /  "+(s.served?s.served.length+" served":s.booked+" booked"):s.canHold?s.waiting+" waiting":"Spectators"}</text>
   </panel>
   {v.game.phase==="playing"&&<panel class="hint">
    {s.canGate&&<Cue id="gate">{s.closed?"Open gate":"Close gate"}</Cue>}
    {s.canHold&&<Cue id="hold">{s.hold?"Resume":"Hold"}</Cue>}
    <Cue id="view">Camera</Cue>
   </panel>}
 </screen><Overlay/></>
}
