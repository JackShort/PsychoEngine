// @use play

function handle(e,s,u){options(e,s,u)}
function view(v){
 const g=v.game
 if(g.phase==="menu")return <Menu chapter="Rewind" start="Enter" tips="Hold Space as you cross with D. Release on the far switch."/>
 const s=g.state
 const weight=p=>p.copy?(p.player?"Both":"Echo"):(p.player?"You":"Empty")
 return <>
   <screen id="trail">
     <panel class="score">
       <Pill value={weight(s.left)} label="Left"/>
       <Pill value={weight(s.right)} label="Right"/>
     </panel>
     <panel id="tape">
       <text class="eyebrow">{((120-s.path.length)/60).toFixed(2)+" s"}</text>
       <panel id="time"><panel style={{background:"#80d7ef",width:((1-s.path.length/120)*100)+"%"}}/></panel>
       <text id="prompt">{g.hud.prompt||"Light both switches"}</text>
     </panel>
   </screen>
   <Overlay success="In sync" failure="Time up"/>
 </>
}
