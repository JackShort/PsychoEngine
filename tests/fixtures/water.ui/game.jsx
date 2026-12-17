// @use play
function handle(e,s,u){options(e,s,u)}
function view(v){
 if(v.game.phase==="menu")return <Menu chapter="Reference" start="Enter" tips="Space changes the camera"/>
 return <><screen id="readings"><panel class="score"><Pill label="Surface" value={v.game.state.mode}/></panel></screen><Overlay/></>
}
