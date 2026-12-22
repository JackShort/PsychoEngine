function view(u){
  if(u.game.phase==="playing"){
    const s=u.game.state
    return <screen><text id="score" role="status">{"Rung "+s.rung+" of "+s.attempts}</text></screen>
  }
  return <screen id="menu">
    <heading>{u.game.title}</heading>
    <text>Hold Space, let go, and ring the bell.</text>
    <button id="begin" autofocus onPress="begin">Start</button>
  </screen>
}
function handle(e){if(e.action==="begin")command("start")}
