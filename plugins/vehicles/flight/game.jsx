// @use play
function handle(e,s,u){options(e,s,u)}
function view(u){
 if(u.game.phase==="menu")return <Menu chapter="Valley air service    /    Route 02" start="Begin flight" tips="F  Take control     C  Change camera"/>
 const s=u.game.state,deg=180/Math.PI
 const volts=(v)=>Math.round(v*10)/10
 return <><screen id="aviation">
    <panel class="status">
       <text class="station">{s.manual?"Hand flying":"Flight director"}</text>
       <text id="phase" class="mainline">{s.phase}</text>
    </panel>
    <panel class="ribbon">
       <panel class="reading"><text class="station">Airspeed</text><text id="speed" class="readout">{Math.round(s.speed*3.6)+" km/h"}</text></panel>
       <panel class="reading"><text class="station">Height</text><text id="height" class="readout">{volts(Math.max(s.h,0))+" m"}</text></panel>
       <panel class="reading"><text class="station">Bank</text><text id="bank" class="readout">{Math.round(-s.bank*deg)+"°"}</text></panel>
       <panel class="reading"><text class="station">Crosswind</text><text id="wind" class="readout">{volts(s.wind[0])+" m/s"}</text></panel>
       <panel class="reading"><text class="station">Wheels</text><text id="gear" class="readout">{s.contacts+" / 4"}</text></panel>
    </panel>
    <panel class="notes">
       <text class="station" id="lens">{["Chase","Quarter","Tail","Undercarriage"][s.view]}</text>
       <text id="surface" class="note">{s.view===2?"Elevator "+volts(s.deflections[0]*deg)+"°   Rudder "+volts(s.deflections[1]*deg)+"°":"C  Camera     F  Controls"}</text>
       {s.manual&&<text class="note">W/S Climb    A/D Bank    E/Q Thrust    Space Brake</text>}
    </panel>
 </screen><Overlay/></>
}
