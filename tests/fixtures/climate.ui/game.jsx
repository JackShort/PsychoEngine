// @use play

function handle(e,s,u){options(e,s,u)}
function view(v){
 if(v.game.phase==="menu")return <Menu chapter="Reference" start="Observe"/>
 return <><screen id="readings"><panel class="score"><Pill label="Weather" value={v.game.state.phase}/></panel></screen><Overlay/></>
}
