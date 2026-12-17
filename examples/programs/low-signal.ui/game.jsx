// @use play
function handle(e,s,u){options(e,s,u)}
function view(v){
 const g=v.game,h=g.hud||{},s=g.state||{},use=g.touch?"Switch":"E"
 if(g.phase==="menu")return <Menu chapter="Pumping station 07" title="LOW SIGNAL" start="Go below"
 tips="WASD to move. Drag to look. E to switch. Hold Space for a strong beam or Shift to walk quietly."/>
 return <>
   <screen id="signal">
     <panel class="score">
       <Pill value={(s.links||0)+"/2"} label="Power"/>
       <text class="task">{h.task}</text>
     </panel>
     {!!h.goal&&!h.escape&&!s.notice&&!h.danger&&<panel class="goal" world={h.goal}><text class="readout">{h.distance+" m"}</text></panel>}
     <panel class="dot"/>
     <panel class="indicator">
       <text class="readout">BEAM</text>
       <panel class="battery"><panel class="gauge" style={{width:(h.signal||0)+"%"}}/></panel>
       <text class="readout">{(h.signal||0)+"%"}</text>
     </panel>
     {!!h.danger&&<text class="warning">{!h.aiming?"Turn toward the sound":g.touch?"Hold Beam":"Hold Space on it"}</text>}
     {!!h.prompt&&<text class="trigger">{use+"   "+h.prompt}</text>}
     {s.shock>0&&<panel class="burn"/>}
     {g.touch&&<panel class="touch"><Hold name="moveY">Walk</Hold><Hold name="use">Switch</Hold><Hold name="boost">Beam</Hold></panel>}
   </screen>
   <Overlay success="Daybreak" failure="Signal lost"/>
 </>
}
