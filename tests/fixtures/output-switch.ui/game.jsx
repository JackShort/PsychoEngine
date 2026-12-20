// @use play
// Three buttons hand the platform's `output` command a mode while the game
// runs; the line under them shows what the platform reports back.
function handle(e,s,u){
  if(e.action==="output"){command("output",{mode:e.value});return}
  options(e,s,u)
}
function view(v){
  if(v.game.phase==="menu")return <Menu chapter="Output" start="Enter"/>
  if(v.game.phase!=="playing")return <Overlay/>
  const out=v.game.display?.output||{}
  return <>
    <panel class="range">
      {["sdr","hdr","auto"].map(m=><button id={"out-"+m} onPress="output" value={m}
         class={out.requested===m?"action chosen":"action"}>{m.toUpperCase()}</button>)}
      <text id="output-state" role="status">{(out.requested||"?")+" → "+(out.mode||"?")}</text>
    </panel>
    <Overlay/>
  </>
}
