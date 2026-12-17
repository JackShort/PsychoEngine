function Button(p){
  return <button id={p.id} class={p.accent?"button accent":"button"} onPress={p.action||p.id}
       stringKey={p.id} autofocus={p.main||false}>{p.children}</button>
}
function Mark(p){return <image id={p.id} class="rose" src="rose"/>}
function handle(e,s,v){
   if(e.action==="begin"){s.screen="inventory";command("start")}
   if(e.action==="close"||e.action==="back")s.screen="hud"
   if(e.action==="inventory")s.screen="inventory"
   if(e.action==="talk")s.screen="talk"
   if(e.action==="choose")s.chosen=Number(e.id.slice(5))
   if(e.action==="place"){
      s.placed=Number(e.detail.from.slice(5))
      s.chosen=s.placed
      send({kind:"place",volume:s.placed})
   }
   if(e.action==="east"||e.action==="west"){
      s.answer=e.action;s.screen="hud"
      send({kind:"reply",text:s.answer})
   }
   if(e.action==="stamp")emit("stamp")
}
function Collection(v){
 const names=["Tidelines","Amber Coast","Sundial","Moss Gardens","Black Lake","Meridian","Tide Tables","Fir Valley"]
 const volumes=Array.from({length:120},(_,i)=>i+1)
 const cards=virtualize("volumes",volumes,54,4,n=>
   <button id={"book-"+n} aria-label={names[(n-1)%names.length]} selected={v.state.chosen===n} draggable onPress="choose" class="card">
     <text class="number">{n<10?"0":""}{n}</text>
     <text>{names[(n-1)%names.length]}</text>
   </button>)
 return <dialog id="inventory" class="panel">
   <panel class="titleline"><text class="subtitle" stringKey="bag"/><Button id="close">Return</Button></panel>
   <list id="volumes">{cards}</list>
   <button id="slot" class="slot" dropTarget onDrop="place">
     {v.state.placed?"Volume "+v.state.placed+" packed":"Drag a volume here"}
   </button>
   <Button id="talk" accent>Speak to the courier</Button>
 </dialog>
}
function Dialogue(v){
 return <dialog id="dialogue" class="panel">
   <text class="subtitle">The courier</text>
   <text class="note">The river has fallen. We have two paths to the next collection.</text>
   <Button id="east" main accent/>
   <Button id="west"/>
 </dialog>
}
function view(v){
 const s=v.state
 if(v.game.phase==="menu"||s.screen==="start"){
    return <screen id="start" class="menu">
       <image id="paper" slice={7} src="frame"/>
       <Mark id="seal"/>
       <text class="eyebrow" stringKey="title"/>
       <heading id="opening">Folio</heading>
       <Button id="begin" main accent/>
       <text class="detail">ARCHIVE   /   VOL. 01</text>
    </screen>
 }
 return <>
  <screen id="hud">
     <panel class="topbar">
        <Mark id="brand"/>
        <text id="replies" aria-live="polite">{(v.game.state.answer||"No route")+"   /   "+v.game.state.stamps+(v.game.state.stamps===1?" stamp":" stamps")}</text>
        <Button id="stamp" accent>Stamp</Button>
        <Button id="bag-button" action="inventory">Bag</Button>
     </panel>
     <text class="anchor" id="label" world={[0,1.52,0]}>Archive chest</text>
  </screen>
  {s.screen==="inventory"&&Collection(v)}
  {s.screen==="talk"&&Dialogue(v)}
 </>
}
