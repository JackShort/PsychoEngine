// @use play
function handle(e,s,u){options(e,s,u)}
function view(u){
 if(u.game.phase==="menu")return <Menu chapter="Field studies    /    Water and air" start="Start study" tips="C  Camera     F  Change flow"/>
 const s=u.game.state,a=s.status||{},v=s.volume||{},p=s.profile||{}
 const round=n=>Math.round((n||0)*1000)/1000
 const name=["","Planar gas","Volume gas","Shallow water","Planar FLIP","Volume FLIP"][a.solver||0]
 const info=a.solver===3?round(v.meanDepth)+" m deep":a.solver<3?(s.visibility?round(s.visibility.transmittance)+" transmitted":round(s.tangent)+" m/s²"):round(v.transit)+" m³ in flight"
 return <><screen id="fluid">
  <panel class="label">
    <text class="kicker">{name}</text><text id="phase" class="title2">{s.phase}</text>
    <text id="reading" class="line">{info}</text>
    <text id="tick" class="tiny">{"Tick "+(a.tick||0)+"   /   "+(p.activeCells||0)+" active cells"}</text>
  </panel>
  <panel class="hint">
    <text class="kicker" id="lens">{["Overview","Detail","Alternate"][s.view]}</text>
    <text class="line">C  Camera     F  Change flow</text>
  </panel>
 </screen><Overlay/></>
}
