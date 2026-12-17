// @use play
function handle(e,s,u){options(e,s,u)}
function Intro(p,u){
 return <screen id="menu" class="landing">
   <panel class="column">
     <panel class="chapter"><panel class="rule"/><text class="eyebrow">EV 07   /   Test circuit</text></panel>
     <heading id="title">{u.game.title}</heading>
     <text class="summary">{u.game.description}</text>
     <panel class="options">
       <Key id="begin" main>Drive</Key>
       {u.game.hasSave&&<Key id="load">Continue</Key>}
     </panel>
     <text class="tips">WASD drive     X reverse     C camera</text>
     <text class="tips">Space handbrake              R reset</text>
   </panel>
 </screen>
}
function Reading(p,u){
 const s=u.game.state,i=p.i,grip=s.use[i],load=Math.round(s.load[i]/100)/10
 return <panel class="reading">
   <text class="tyre">{["FL","FR","RL","RR"][i]}</text>
   <text id={"load"+i} class="load">{load}</text>
   <text id={"use"+i} class={grip>=95?"limit":"grip"}>{grip+"%"}</text>
 </panel>
}
function view(v){
 if(v.game.phase==="menu")return <Intro/>
 const s=v.game.state
 const surface=s.contacts<1?"Air":s.ground===20?"Sand":s.ground===30?"Wet":"Tarmac"
 return <><screen id="drive">
   <panel class="score">
      <panel class="pill"><text id="speed" class="number">{s.speed}</text><text class="label">km/h</text></panel>
      <Pill label="kW" value={s.power}/>
      <text id="surface" class="surface">{surface}</text>
   </panel>
   <panel class="sector">
     <text class="label">Lap {s.laps+1}   /   Gate {s.check+1} of 4</text>
     <text id="lens" class="lens">{["Chase","Front","Side"][s.view]}</text>
   </panel>
   <panel class="telemetry">
      <panel class="reading">
        <text class="tyre label">Tyre</text><text class="load label">kN</text><text class="grip label">Use</text>
      </panel>
      <Reading i={0}/><Reading i={1}/><Reading i={2}/><Reading i={3}/>
   </panel>
 </screen><Overlay/></>
}
