// @use play

function handle(e,s,u){options(e,s,u)}
function Target(p){
 const m=p.marker
 return <panel id={"signal"+p.index} class={m.focus?"target locked":m.shape==="ring"?"target warning":"target"} world={m.position}/>
}
function view(v){
 const g=v.game,s=g.state||{},signals=g.hud?.markers||[]
 if(g.phase==="menu")return <Menu chapter="Tethys   /   Outer orbit" start="Launch" tips="WASD to fly. Mouse or arrows to aim. Hold F to track and Space to fire. Shift to boost."/>
 return <>
  <screen id="flight">
    <panel class="score">
      <Pill value={s.hull+"%"} label="Shield"/>
      <Pill value={s.score+"/5"} label="Cleared"/>
      <Pill value={Math.round(s.speed||0)} label="m/s"/>
    </panel>
    <panel class="cross"><panel class="dot"/></panel>
    {signals.map((m,i)=><Target marker={m} index={i}/>)}
    {s.last>0&&<text class="notice">INTERCEPTOR OFFLINE</text>}
    {s.hurt>0&&<panel class="damage" style={{opacity:s.hurt/16}}/>}
    {g.touch&&<panel class="touch"><Hold name="track">Track</Hold><Hold name="fire">Fire</Hold><Hold name="moveY">Fly</Hold></panel>}
  </screen>
  <Overlay success="Orbit secured" failure="Signal lost"/>
 </>
}
