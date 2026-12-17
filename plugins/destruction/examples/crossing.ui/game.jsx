// @use play
function handle(e,s,u){
 if(u.game.input?.bindings)
    for(const b of u.game.input.bindings)s.keys[b.id]=b.keys[0]||"—"
 if(e.action==="pulse"&&u.game.phase==="playing")emit(e.value)
 else options(e,s,u)
}
function Command(p,v){
 const name=v.game.input?.bindings?.find(x=>x.id===p.id)?.keys[0]||v.state.keys[p.id]
 return <button id={"op-"+p.id} onPress="pulse" value={p.id} class={p.primary?"op hot":"op"}>
    <text class="key">{name?.replace("Key","")}</text>
    <text>{p.children}</text>
 </button>
}
function view(v){
 const s=v.game.state
 if(v.game.phase==="menu")return <screen class="landing" id="menu">
   <panel class="paper">
     <text class="tag">Nº 04      /      CANAL POST</text>
     <heading id="title">{v.game.title}</heading>
     <text class="summary">{v.game.description}</text>
     <panel class="options">
       <Key id="begin" main>{s.offline?"View the lock":"Begin crossing"}</Key>
       {v.game.hasSave&&<Key id="load">Continue</Key>}
     </panel>
   </panel>
 </screen>
 const step=s.offline?"Gate secured":s.closed?s.delivered?"Delivery complete":"Open the lock":
        s.travelling?"Cart in transit":s.arrived>s.lastDrop?"Close the lock":s.free?"Send the cart":"Seal moving"
 return <><screen id="canal">
   <panel class="mission">
     <text class="tag">CITRINE    /    {s.arrived+" THROUGH"}</text>
     <heading id="task">{s.note||step}</heading>
   </panel>
   {v.game.phase==="playing"&&<panel class="tools">
     {!s.offline&&<Command id="release" primary={s.closed}>Open</Command>}
     {!s.offline&&<Command id="dispatch" primary={s.free&&!s.travelling&&s.arrived===s.lastDrop}>Send</Command>}
     {!s.offline&&<Command id="restore" primary={!s.closed&&s.arrived>s.lastDrop}>Close</Command>}
     <Command id="view">View</Command>
   </panel>}
 </screen><Overlay/></>
}
