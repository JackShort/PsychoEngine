// Customize this file to replace any screen, or supply new components.
function handle(event,state,ui) {
  options(event,state,ui)
}
function view(ui) {
  const game=ui.game
  if(game.phase==="menu") return <Menu chapter="" start="Play"/>
  const line=game.hud?.message
  return <>
    <screen id="hud">
      {!!line&&<text id="message" class="caption">{line}</text>}
    </screen>
    <Overlay success="Complete" failure="Game over"/>
  </>
}
