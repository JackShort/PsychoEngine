// Common player controls. Import this library from project JSX, then supply
// view, handle and project screens. No game name reaches the host.
function Key(p){
  return <button class={p.main?"action main":"action"} id={p.id} onPress={p.action||p.id}
     autofocus={!!p.main} disabled={!!p.disabled}>{p.children}</button>
}
function Pill(p){
  return <panel class="pill"><text class="number">{p.value}</text><text class="label">{p.label}</text></panel>
}
function Menu(p,u){
  return <screen id="menu" class="landing">
    <panel class="column">
      <panel class="chapter"><panel class="rule"/><text class="eyebrow">{p.chapter}</text></panel>
      <heading id="title">{p.title||u.game.title}</heading>
      <text class="summary">{p.summary||u.game.description}</text>
      <panel class="options">
        <Key id="begin" main>{p.start||"Start"}</Key>
        {u.game.hasSave&&<Key id="load">Continue</Key>}
      </panel>
      <text class="tips">{p.tips}</text>
    </panel>
  </screen>
}
function options(e,s,u){
  const action=e.action
  const phase=u.game.phase
  if(action==="exportRecording"||action==="importRecording"){command(action);return}
  if(action==="controls"){s.controls=true;return}
  if(action==="restore-keys"){command("rebind",{reset:true});command("cursor",{mode:"default",persist:true});return}
  if(action==="mouse-mode"){
     const mode=u.game.cursor?.mode||u.game.input?.cursor||"visible"
     const next=mode==="captured"?"visible":mode==="visible"?"hidden":(u.game.input?.look?"captured":"visible")
     command("cursor",{mode:next,persist:true})
     return
  }
  if(action==="key-capture"){command("rebind",{ref:e.value,listen:true});return}
  if((action==="back"||action==="bindings-done")&&s.controls){
     command("rebind",{remap:{}});s.controls=false;return
  }
  if(action==="begin"){s.saved=false;command("start",e.value||{})}
  if(action==="back"||action==="pause"){
    if(phase==="playing"||phase==="replay")command("pause")
    if(phase==="paused")command("resume")
  }
  if(action==="audio")command("audio",{sound:!u.game.settings.sound})
  if(["menu","restart","load","resume","replay","save"].includes(action)){
     s.saved=action==="save"
     command(action)
  }
  if(action==="hold")command("axis",{name:e.value,value:1})
  if(action==="release")command("axis",{name:e.value,value:0})
}
function Controls(p,u){
 const a=u.game.input
 const mouse=u.game.cursor?.mode||a.cursor||"visible"
 const keys=a.bindings
 const short=value=>value?.replace("Key","").replace("Digit","").replace("Arrow","")||"—"
 const prompt=a.listening?"Press a key, or Escape to cancel":a.error||"Select an action to change its key"
 return <screen id="controls" class="veil"><dialog class="panel key-sheet" id="bindings">
    <heading class="small-head">Controls</heading>
    <text class="tips" id="binding-status" role="status">{prompt}</text>
    <list class="mapping" id="key-grid">
      <button id="mouse-mode" class="action binding" onPress="mouse-mode" aria-label={"Cursor in play   "+mouse}>
        <text>Cursor in play</text><text class="keyCode">{mouse==="captured"?"Captured":mouse==="hidden"?"Hidden":"Visible"}</text>
      </button>
      {keys.map((b,i)=><button id={"remap-"+i} class={a.listening===b.ref?"action capture":"action binding"}
        onPress="key-capture" value={b.ref} aria-label={b.label+"   "+short(b.keys[0])}>
        <text>{b.label}</text><text class="keyCode">{a.listening===b.ref?"…":short(b.keys[0])}</text>
      </button>)}
    </list>
    <panel class="keys-bottom"><Key id="bindings-done" main>Done</Key><Key id="restore-keys">Defaults</Key></panel>
 </dialog></screen>
}
function Overlay(p,u){
  const g=u.game,result=g.outcome
  if(g.phase==="paused"&&u.state.controls&&g.input?.bindings?.length)return <Controls/>
  if(g.phase==="paused")return <screen id="pause-screen" class="veil">
    <dialog id="paused" class="panel">
      <heading class="small-head">Paused</heading>
      <Key id="resume" main>Resume</Key>
      <Key id="save">{u.state.saved&&g.persistence?.tick===g.tick?"Saved":"Save"}</Key>
      {g.persistence?.mode==="memory"&&<text id="storage" role="status">{g.persistence.reason}</text>}
      {!!g.persistence?.error&&<text id="restore-error" role="alert">{g.persistence.error}</text>}
      {!!g.persistence?.recovered&&<text id="prior-save" role="status">Recovered the previous save.</text>}
      {g.hasSave&&<Key id="load">Load</Key>}
      {g.hasSave&&<Key id="replay">Watch replay</Key>}
      {!!g.input?.bindings?.length&&<Key id="controls">Controls</Key>}
      <Key id="audio">{g.settings.sound?"Mute":"Enable sound"}</Key>
      <panel class="record-buttons">
        {g.hasSave&&<Key id="exportRecording">Save file</Key>}
        <Key id="importRecording">Open file</Key>
      </panel>
      <Key id="menu">Main menu</Key>
    </dialog>
  </screen>
  if(g.phase==="result"&&result)return <screen id="result" class="veil">
    <dialog id="end" class="panel">
      <text class="eyebrow">{g.title}</text>
      <heading class="small-head">{(p.win??(result.winner===0))?p.success:p.failure}</heading>
      <text class="report">{result.reason}</text>
      <Key id="restart" main>Play again</Key>
      <Key id="menu">Main menu</Key>
    </dialog>
  </screen>
  return <>
     <button class="pause" id="pause" aria-label="Pause" onPress="pause">II</button>
     {!!g.caption&&<text class="caption">{g.caption}</text>}
  </>
}
function Hold(p){
 return <button id={p.name} class="hold" value={p.name} onPointerDown="hold" onPointerUp="release" onCancel="release">{p.children}</button>
}

// @use play

// The public view model contains committed summaries. All group references in
// platform commands are indices, even for an army other than the first.
function look(angle,zoom,x,z,cut){
 const h=zoom<11?2.9:zoom*.84
 command("camera",{cut,lens:{eye:[x+Math.sin(angle)*zoom,h,z+Math.cos(angle)*zoom],target:[x,h<4?1.65:0,z],fov:h<4?48:52}})
}
function choose(ids){
 command("select",{ids});command("sound",{cue:"choose"})
}
function handle(e,s,u){
 const g=u.game,b=g.hud,a=e.action||"",d=e.detail||{}
 if(["begin","watch","restart"].includes(a)){
   const seat=a==="watch"?255:a==="restart"?b.seat:s.side||0
   s.side=seat===255?0:seat;s.focus=null;s.zoom=67;s.slow=false;s.labels=true;s.drag=null
   const first=b.groups.find(q=>q.t===s.side)
   s.angle=first?Math.round(Math.atan2(first.p[0],first.p[1])*2/Math.PI)*Math.PI/2:0
   s.x=0;s.z=0
   command("start",{seat});look(s.angle,s.zoom,0,0,true)
   if(seat!==255)command("select",{ids:b.groups.map((q,i)=>q.t===seat?i:-1).filter(i=>i>=0)})
   return
 }
 if(a==="side"){s.side=e.value;command("sound",{cue:"choose"});return}
 if(a==="menu"){s.focus=null;s.drag=null}
 options(e,s,u)
 if(g.phase!=="playing"&&g.phase!=="replay")return
 const all=b.groups.map((q,i)=>q.t===b.seat&&q.n?i:-1).filter(i=>i>=0)
 const ids=g.selected.filter(i=>all.includes(i)),sel=ids.length?ids:all
 function order(action,opts={}){
  if(!sel.length||g.phase!=="playing")return
  command("order",{groups:sel,action,...opts})
  command("sound",{cue:"confirm"})
 }
 if(a==="company"){
   const i=e.value
   if(b.groups[i].t===b.seat)choose(d.shift?(ids.includes(i)?ids.filter(x=>x!==i):ids.concat(i)):[i])
   else if(b.seat===255||g.phase==="replay"){s.focus=i;s.zoom=9;s.cut=true}
   else order("engage",{target:i})
 }
 if(a==="all")choose(all)
 if(a.startsWith("unit")){
    const roster=b.seat===255?b.groups.map((q,i)=>q.t===s.side&&q.n?i:-1).filter(i=>i>=0):all
    const i=roster[Number(a.slice(4))]
    if(i!==undefined){
      if(b.seat===255){s.focus=i;s.zoom=9;s.cut=true}
      else choose([i])
    }
 }
 if(["advance","regroup","holdLine","rally"].includes(a))order(a==="holdLine"?"hold":a)
 if(a==="labels")s.labels=!s.labels
 if(a==="slow"){s.slow=!s.slow;command("speed",{rate:s.slow?.3:1})}
 if(a==="overview"){s.focus=null;s.x=0;s.z=0;s.zoom=67;look(s.angle,s.zoom,0,0,true)}
 if(a==="follow"){s.focus=sel[0]??b.groups.findIndex(q=>q.n>0);s.zoom=9;s.cut=true}
 if(a==="down"){s.drag=d.point;s.moved=false;s.heading=s.angle}
 if(a==="orbit"&&s.drag){
   const dx=d.point[0]-s.drag[0],dy=d.point[1]-s.drag[1]
   if(Math.abs(dx)+Math.abs(dy)>4){
     s.moved=true;s.angle=s.heading+dx*.006
     look(s.angle,s.zoom,s.x,s.z,false)
   }
 }
 if(a==="ground"&&s.drag){
   s.drag=null
   if(!s.moved&&d.world){
     const x=Math.round(d.world[0]*100),z=Math.round(d.world[2]*100)
     if(Math.abs(x)<=5200&&Math.abs(z)<=5200)order("move",{point:[x,z],append:!!d.shift})
   }
 }
 if(a==="zoom"){
   const m=d.delta>0?1.14:.87
   s.zoom=Math.max(6,Math.min(85,s.zoom*m))
   if(s.focus==null&&d.world&&m<1){
     s.x+=(d.world[0]-s.x)*.16;s.z+=(d.world[2]-s.z)*.16
   }
   look(s.angle,s.zoom,s.x,s.z,false)
 }
}
function view(v){
 const g=v.game,b=g.hud,s=v.state,side=s.side||0,teams=g.teams
 if(g.phase==="menu")return <screen id="menu" class="landing">
  <panel class="column">
    <panel class="chapter"><panel class="rule"/><text class="eyebrow">The valley campaign</text></panel>
    <heading id="title">{g.title}</heading>
    <text class="summary">{s.summary||g.description}</text>
    <panel class="houses">{teams.map((t,i)=>
       <button class={side===i?"house chosen":"house"} id={"choose-"+t.id} value={i} onPress="side">
          <panel class="flag" style={{background:t.color}}/><text>{t.name}</text>
       </button>)}</panel>
    <panel class="options">
       <Key id="begin" main>{"Lead "+teams[side].name}</Key>
       <Key id="watch">Watch</Key>
       {g.hasSave&&<Key id="load">Continue</Key>}
    </panel>
    <text class="tips">{s.tips||"Select a banner to lead, or watch the field."}</text>
  </panel>
 </screen>
 const spectator=b.seat===255||g.phase==="replay"
 const live=g.phase==="playing"||g.phase==="replay"
 const chosen=b.groups.filter((q,i)=>g.selected.includes(i)&&q.n)
 const f=s.focus==null?null:b.groups[s.focus]
 if(f&&live){
    s.x=f.p[0];s.z=f.p[1]
    look(s.angle,s.zoom,s.x,s.z,!!s.cut);s.cut=false
 }
 const winner=g.outcome?.winner,won=winner===b.seat||b.seat===255
 const last=b.receipt
 const status=last&&!last.accepted&&b.tick-last.tick<120?last.reason:chosen.length===1?
    chosen[0].k+"    /    "+chosen[0].n+" present    /    "+chosen[0].morale+" morale":
    spectator?"Select a flag to follow":"Select a flag, then click a destination or rival"
 const buttons=spectator?[]:[["all","All","A"],["advance","Advance","G"],["holdLine","Hold","H"],["rally","Rally","R"],["regroup","Regroup","B"]]
 buttons.push([f?"overview":"follow",f?"Overview":"Follow",f?"V":"F"],["slow",s.slow?"1x":"0.3x","T"],["labels",s.labels?"Hide":"Show","L"])
 return <>
   <screen id="battle">
     <panel id="field" onPointerDown="down" onPointerUp="ground" onDrag="orbit" onWheel="zoom"/>
     {live&&s.labels&&b.groups.map((q,i)=>q.n>0&&
       <button id={"group-"+i} value={i} onPress="company" onWheel="zoom" world={[q.p[0],2.9,q.p[1]]} depth="always"
         aria-label={teams[q.t].name+" "+q.k+" "+q.n} class={g.selected.includes(i)?"tag active":"tag"}
         style={{background:teams[q.t].color}}>{q.n}</button>)}
     <panel class="score">{teams.map((t,i)=>
      <panel class="pill"><panel class="flag" style={{background:t.color}}/>
        <text class="label">{t.name}</text><text class="number">{b.armies[i].active}</text>
      </panel>)}</panel>
     <panel id="dock">
        <text id="hint">{status}</text>
        <panel id="orders">{buttons.map(row=><button id={row[0]} onPress={row[0]} class="order">
         <text class="letter">{row[2]}</text><text>{row[1]}</text></button>)}</panel>
     </panel>
   </screen>
   <Overlay win={won} success={teams[winner]?teams[winner].name+" stands":"Field divided"} failure="Banner fallen"/>
 </>
}
