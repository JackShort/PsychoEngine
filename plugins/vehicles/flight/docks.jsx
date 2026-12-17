// @use play
function handle(e,s,u){options(e,s,u)}
function view(u){
 const s=u.game.state
 const rounded=(v,precision=100)=>Math.round(v*precision)/precision
 if(u.game.phase==="menu")return <Menu chapter={s.space?"Orbital service   /   Tug 17":"Terminal operations    /    Deck 08"} start={s.space?"Begin rendezvous":"Begin crossing"} tips="F  Take control     C  Change camera"/>
 return <><screen id="aviation">
    <panel class="status">
       <text id="assist" class="station">{s.manual?"Hand control":"Guidance"}</text>
       <text id="phase" class="mainline">{s.phase}</text>
    </panel>
    <panel class="ribbon">
       <panel class="reading"><text class="station">Speed</text><text id="speed" class="readout">{rounded(s.speed)+" m/s"}</text></panel>
       <panel class="reading"><text class="station">{s.space?"Range":"Gap"}</text><text id="range" class="readout">{s.space?rounded(s.range)+" m":s.probes?rounded(s.gap)+" m":"—"}</text></panel>
       <panel class="reading"><text class="station">{s.space?"Left":"Lift"}</text><text id="left" class="readout">{Math.round(s.space?s.left:s.lift)+" N"}</text></panel>
       <panel class="reading"><text class="station">{s.space?"Right":"Fan"}</text><text id="right" class="readout">{Math.round(s.space?s.right:s.fan)+" N"}</text></panel>
       <panel class="reading"><text class="station">{s.space?"Heading":"Probes"}</text><text id="gear" class="readout">{s.space?Math.round(s.heading*180/Math.PI)+"°":s.probes+" / 4"}</text></panel>
    </panel>
    <panel class="notes">
       <text class="station" id="lens">{s.space?["Chase","Orbit","Bow"][s.view]:["Chase","Side","Bow"][s.view]}</text>
       <text id="surface" class="note">{s.space?"Yaw "+Math.round(s.moment)+" N·m":"Deck "+rounded(s.platform)+" m/s"}</text>
       <text class="note">{s.manual?s.space?"W Both    A/D Single    Space Cut":"W/S Fan    A/D Steer    Space Cut":"C  Camera     F  Controls"}</text>
    </panel>
 </screen><Overlay/></>
}
