// @use play
function handle(e,s,u){
  options(e,s,u)
  if(e.action==="aim"&&e.detail.world)send({kind:"mark",position:e.detail.world})
}
function view(u){
 if(u.game.phase==="menu")return <Menu chapter="Orthographic" start="Measure" tips="A and D move the camera. Click to sample a point."/>
 return <><screen id="board">
  <panel id="field" onPointerDown="aim"/>
  <panel class="score"><Pill label="Ticks moved" value={u.game.state.offset}/>
     <Pill label="Marks" value={u.game.state.hits}/></panel>
  <text id="caption" world={[4,3.7,0]} depth="always">B</text>
 </screen><Overlay/></>
}
