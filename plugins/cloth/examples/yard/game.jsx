function handle(e,s,u){
  if(e.action==="start")command("start",{})
  else if(e.action==="back")command(u.game.phase==="paused"?"resume":"pause")
  else if(e.action==="resume")command("resume")
  else if(e.action&&u.game.phase==="playing")emit(e.action)
}
function Tool(p){
  return <button id={p.id} onPress={p.id} class={p.hot?"tool hot":"tool"}>
    <text class="shortcut">{p.hint}</text><text>{p.children}</text>
  </button>
}
function view(u){
  const g=u.game,s=g.state
  if(g.phase==="menu"||g.phase==="paused"){
    const first=g.phase==="menu"
    return <screen class="entry" id="opening">
      <panel class="masthead">
        <panel class="mark"><panel class="gold"/><text class="eyebrow">THE SAILMAKER’S YARD</text></panel>
        <heading>Windward</heading>
        <text class="copy">Put the canvas and cloak to the test. Change the wind, open the sail seam and watch the load shift.</text>
        <button id="enter" onPress={first?"start":"resume"} autofocus>{first?"Enter the yard":"Resume"}</button>
      </panel>
    </screen>
  }
  return <screen id="work">
    <panel id="gauge">
      <text class="eyebrow">{s.direction===1?"ONSHORE":"OFFSHORE"}</text>
      <text class="figure">{(s.speed||0).toFixed(1)+" m/s"}</text>
      <panel class="divider"/>
      <text class="figure">{(s.load||0)+" N"}</text>
      <text class="tag">sail load</text>
    </panel>
    <panel id="flag"><text role="status">{s.failed?"Command declined":s.cut?"Open seam   "+s.opening+" cm":"Seam intact"}</text></panel>
    {s.indexed?<panel id="detail">
      <Tool id="stitch" hint="X">Split center</Tool>
      <Tool id="clasp" hint="L">{s.released?"Fasten":"Unclasp"}</Tool>
      <Tool id="overlay" hint="G">{["Inspect","Pins","Mesh","Contacts","Strain","Density"][s.overlay]}</Tool>
    </panel>:null}
    <panel id="tools">
      <Tool id="wind" hint="W">Wind</Tool>
      <Tool id="gust" hint="Space" hot>Gust</Tool>
      <Tool id="turn" hint="D">Reverse</Tool>
      <Tool id="tear" hint="T">Tear</Tool>
      <Tool id="mend" hint="R">Mend</Tool>
      <Tool id="view" hint="C">View</Tool>
    </panel>
  </screen>
}
