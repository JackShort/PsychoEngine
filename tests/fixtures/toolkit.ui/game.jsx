// Camp: one screen that uses every control of the UI toolkit. Tabs switch
// pages. The pack is a drag-and-drop grid that a controller can work too.
// The journal is a multi-line editor, the options are selects, the labels
// are rich text, and emptying the pack asks first in a modal dialog.
const SIZES=[["1","Normal"],["1.25","Large"],["1.5","Largest"]]
const THEMES=[["dusk","Dusk"],["noon","Noon"]]
function Slot(p){
  return <button id={p.list+"-"+p.index} class="slot" value={{list:p.list,index:p.index}}
    aria-label={p.item||"Empty "+p.list+" slot"} draggable={!!p.item} dragKind="item"
    dragData={{list:p.list,index:p.index,name:p.item}} dropTarget accepts="item" onDrop="move">{p.item||""}</button>
}
function Choice(p){
  return <select id={p.id} aria-label={p.label} value={p.value} onChange={p.id}>
    {p.options.map(o=><option value={o[0]}>{o[1]}</option>)}
  </select>
}
function view(u){
  const s=u.state
  const carried=s.bag.concat(s.belt).filter(item=>item).length
  return <screen id="camp">
    <heading id="title">Camp <span class="dim">day {s.day}</span></heading>
    <tabs id="pages" aria-label="Camp pages" value={s.page} onChange="page">
      <tab id="tab-pack" value="pack">Pack</tab>
      <tab id="tab-journal" value="journal">Journal</tab>
      <tab id="tab-options" value="options">Options</tab>
    </tabs>
    <tabpanel id="pack" tabs="pages" value="pack">
      <panel id="grids" spatial>
        <panel id="bag" class="grid" spatial>{s.bag.map((item,i)=><Slot list="bag" index={i} item={item}/>)}</panel>
        <panel id="belt" class="grid" spatial>{s.belt.map((item,i)=><Slot list="belt" index={i} item={item}/>)}</panel>
      </panel>
      <text id="purse">You carry <icon src="coin" alt="coins:"/> <span class="gold">{s.gold} gold</span> and <span class="strong">{carried}</span> things.<br/>Drag a thing to another slot, or press <span class="key">X</span> to lift it.</text>
      <status id="log">{s.log}</status>
      <button id="reset" onPress="ask">Empty the pack</button>
    </tabpanel>
    <tabpanel id="journal" tabs="pages" value="journal">
      <label id="note-label">Notes for <span class="gold">tomorrow</span></label>
      <textarea id="note" aria-label="Journal" value={s.note} placeholder="Write the day down" onInput="note"/>
      <text id="count">{s.note.length} characters</text>
    </tabpanel>
    <tabpanel id="options" tabs="pages" value="options">
      <label id="size-label">Text size</label>
      <Choice id="size" label="Text size" value={s.size} options={SIZES}/>
      <label id="theme-label">Colours</label>
      <Choice id="theme" label="Colours" value={s.theme} options={THEMES}/>
    </tabpanel>
    {s.ask && <dialog id="confirm" aria-label="Empty the pack?" backdrop onDismiss="keep">
      <panel id="sheet">
        <text id="warning">This drops <span class="strong">all {carried}</span> things you carry.</text>
        <panel id="answers">
          <button id="keep" autofocus onPress="keep">Keep them</button>
          <button id="empty" onPress="empty">Empty</button>
        </panel>
      </panel>
    </dialog>}
  </screen>
}
function handle(e,s){
  if(e.action==="page")s.page=e.detail.value
  if(e.action==="note")s.note=e.detail.text
  if(e.action==="size"){s.size=e.detail.value;command("settings",{textScale:Number(e.detail.value)})}
  if(e.action==="theme"){s.theme=e.detail.value;command("settings",{theme:e.detail.value})}
  if(e.action==="move"){
    const from=e.detail.data,to=e.value
    const held=s[from.list][from.index]
    s[from.list][from.index]=s[to.list][to.index]
    s[to.list][to.index]=held
    s.log=held+" moved to the "+to.list
  }
  if(e.action==="ask")s.ask=true
  if(e.action==="keep")s.ask=false
  if(e.action==="empty"){
    s.bag=s.bag.map(()=>null)
    s.belt=s.belt.map(()=>null)
    s.ask=false
    s.log="The pack is empty"
  }
}
