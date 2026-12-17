// @use play
function handle(e,s,u){options(e,s,u)}
function view(v){
 if(v.game.phase==="menu")return <Menu chapter="Reference" start="Enter"/>
 return <Overlay/>
}
