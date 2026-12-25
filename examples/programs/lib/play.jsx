// Common player controls. Import this library from project JSX, then supply
// view, handle and project screens. No game name reaches the host.
function Key(p){
  return <button class={p.main?"action main":"action"} id={p.id} onPress={p.action||p.id}
     autofocus={!!p.main} disabled={!!p.disabled}>{p.children}</button>
}
function Pill(p){
  return <panel class="pill"><text class="number">{p.value}</text><text class="label">{p.label}</text></panel>
}
// A save of another version plays through first, which can take a minute.
function Opening(p,u){
  const o=u.game.opening
  const done=Math.min(100,Math.floor(100*o.tick/Math.max(1,o.ticks)))
  return <screen id="opening" class="veil">
    <dialog id="opening-save" class="panel" onDismiss="cancelLoad">
      <heading class="small-head" role="status">{o.kind==="replay"?"Opening the replay":"Opening your save"}</heading>
      <panel class="bar" id="opening-bar" role="progressbar" aria-label="Done" min={0} max={100} value={done}>
        <panel class="done" style={{width:done+"%"}}/>
      </panel>
      <Key id="cancelLoad" main>Cancel</Key>
    </dialog>
  </screen>
}
function Menu(p,u){
  if(u.game.opening)return <Opening/>
  return <screen id="menu" class="landing">
    <panel class="column">
      <panel class="chapter"><panel class="rule"/><text class="eyebrow">{p.chapter}</text></panel>
      <heading id="title">{p.title||u.game.title}</heading>
      <text class="summary">{p.summary||u.game.description}</text>
      <panel class="options">
        <Key id="begin" main>{p.start||"Start"}</Key>
        {u.game.hasSave&&<Key id="load">Continue</Key>}
      </panel>
      {!u.game.hasSave&&!!u.game.otherSaves?.some(s=>s.refused||s.reason==="damaged")&&<text id="other-saves" class="tips" role="status">{
        u.game.otherSaves.some(s=>s.refused)
          ?"A saved game from another version of this game is still on this device. This version cannot open it."
          :"A saved game on this device is damaged and cannot be opened."}</text>}
      <text class="tips">{p.tips}</text>
    </panel>
  </screen>
}
function options(e,s,u){
  const action=e.action
  const phase=u.game.phase
  if(action==="exportRecording"||action==="importRecording"){command(action);return}
  // Not for a press beside the box, which is an easy slip.
  if(action==="cancelLoad"){if(e.detail?.reason!=="backdrop")command(action);return}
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
  if(g.opening)return <Opening/>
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
