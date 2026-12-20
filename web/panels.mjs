import {icon,shield} from './marks.mjs'
import {keyDefaults,keyName} from './controls.mjs'

function element(tag,text,cls){
  const el=document.createElement(tag)
  if(text!=null)el.textContent=text
  if(cls)el.className=cls
  return el
}
const row=(...nodes)=>{const el=element('div',null,'buttons');el.append(...nodes);return el}
const act=(text,onclick,cls='secondary',glyph)=>{
  const b=element('button',null,cls)
  if(glyph)b.innerHTML=icon(glyph,18)
  b.append(element('span',text))
  b.onclick=onclick
  return b
}
export class Panels{
  constructor(api){
     this.api=api
     this.capture=null
     const {$,modal,world:w}=api
     $('close-modal').onclick=()=>this.close()
     modal.addEventListener('cancel',e=>{e.preventDefault();this.close()})
     modal.addEventListener('click',e=>{if(e.target===modal)this.close()})
     modal.addEventListener('close',()=>{this.capture=null;w.sound.rebase()})
  }
  open(heading,overline=this.api.world.game?.name||'Battle'){
    const {$,modal,world:w}=this.api
    this.capture=null
    $('modal-title').textContent=heading
    $('panel-overline').textContent=overline
    const content=$('modal-body');content.replaceChildren()
    if(!modal.open)modal.showModal()
    modal.scrollTop=0
    w.sound.rebase()
    return content
  }
  close(){
    const {modal,world:w,$}=this.api
    this.capture=null
    modal.close()
    if(w.playing)$('valley').focus({preventScroll:true})
  }
  battle(){
    const {world:w,modal,menu,save,start,home,$}=this.api
    const box=this.open(w.hud.outcome?'Battle complete':'Battle paused',w.game.name)
    box.append(act('Return to field',()=>this.close(),'gold','play'))
    if(w.hud.outcome)box.append(act('View results',()=>this.outcome(w.review||w.records.last)))
    if(w.mode!=='replay'&&!w.hud.outcome){
       box.append(row(act('Change banner',()=>this.seats()),act('Save',()=>save('manual',()=>this.saves()),'secondary','save')))
       if(w.human)box.append(act('Let the commanders play',()=>this.api.take(255),'text-action','view'))
    }
    box.append(row(act('Settings',()=>this.settings(),'secondary','settings'),act('Battle guide',()=>this.guide(),'secondary','book')))
    box.append(row(act('Restart',()=>this.confirm('Restart this battle?',()=>start(w.hud.seat,w.hud.seed)),'secondary','replay'),act('Saves & replays',()=>this.saves())))
    box.append(act('Main menu',menu,'text-action','back'))
  }
  confirm(question,apply){
    const box=this.open(question)
    box.append(row(act('Cancel',()=>this.battle()),act('Restart',apply,'gold')))
  }
  seats(){
    const {world:w, take, time}=this.api
    const replay=w.mode==='replay'
    const box=this.open('Take command',replay?'Branch at '+time(w.hud.tick):'Choose a banner')
    if(replay)box.append(element('p','The original replay will remain in Saves & replays.'))
    const list=element('div',null,'seats')
    for(const [i,a] of w.game.armies.entries()){
      const b=act(a.name,()=>take(i))
      b.insertAdjacentHTML('afterbegin',shield(a,27))
      b.append(element('strong',String(w.hud.armies[i].active)))
      b.disabled=!w.hud.armies[i].active
      list.append(b)
    }
    box.append(list)
    if(!replay)box.append(act('Observer',()=>take(255),'text-action','view'))
  }
  guide(){
    const {world:w}=this.api
    const box=this.open('Battle guide',w.game?.name)
    const key=k=>keyName(w.settings.keys[k]||keyDefaults[k])
    const owned=w.hud.groups.filter(g=>g.t===w.squad)
    const selectKeys=owned.length<=1?'press 1':'press 1–'+Math.min(9,owned.length)
    const thresholds=w.hud.thresholds
    const crew=owned.some(g=>g.k==='siege')?' A siege model needs both of its crew.':''
    const deadline=w.game.tickLimit===36000?'ten minutes':this.api.time(w.game.tickLimit)
    const list=[
      ['Win the field','Keep your banner flying. The last army with steady or shaken soldiers wins. At '+deadline+', the largest active army wins. Equal leaders draw.'],
      ['Select','Click a company, drag a box or '+selectKeys+'. Shift adds groups. '+key('selectAll')+' selects your army. Tap the field to place an order.'],
      ['Command','Pick open ground to move or an opposing group to engage. Drag with the right mouse button to choose facing. Shift or the queue button adds a follow-up.'],
      ['Company orders','Advance seeks the nearest opponent. Hold clears the queue. Regroup returns a company to its starting position. Rally restores morale and has a cooldown.'],
      ['Morale','A company below '+thresholds.shaken+' morale is shaken. Below '+thresholds.routing+' it may leave the field. Rally before it gets away.'+crew],
      ['Time',key('pause')+' pauses or resumes. Plan orders while paused. Click the speed control to cycle through ½×, 1× and 2×.'],
      ['Camera','Use arrows to pan, Q and E to circle, and the wheel to zoom. Middle drag turns and tilts. '+key('focus')+' follows your selection. '+key('overview')+' returns to the field view.'],
      ['Touch','Tap to select and tap again to move. Drag to pan. Two fingers pinch, turn and tilt. Hold, then drag to preview facing.'],
      ['Controller','Left stick moves the cursor. A confirms, B clears, X selects all, Y follows. Bumpers cycle groups, triggers zoom. Right stick orbits. D-pad up advances, down holds, left regroups and right rallies. Menu pauses.'],
      ['Replay','Save from the battle menu. Watch any saved battle, drag the time slider and choose Play from here to branch.']
    ]
    const dl=element('dl')
    for(const [label,content] of list)dl.append(element('dt',label),element('dd',content))
    box.append(dl,act('Got it',()=>this.close(),'gold'))
  }
  settings(){
    const {world:w,prefs,setQuality,setOutput}=this.api
    const s=w.settings
    const box=this.open('Settings',w.game?.name)
    const input=(label,key,values,fn)=>{
       const el=element('label',null,'setting')
       el.append(element('span',label))
       let field
       if(Array.isArray(values)){
         field=element('select')
         for(const [value,title] of values)field.add(new Option(title,value))
         field.value=String(s[key])
         field.onchange=()=>{s[key]=field.value;if(fn)fn(field.value);prefs()}
       }else if(values){
          field=element('input');field.type='range';Object.assign(field,values);field.value=s[key]
          field.oninput=()=>{s[key]=Number(field.value);prefs()}
       }else{
          field=element('input');field.type='checkbox';field.checked=s[key]
          field.onchange=()=>{s[key]=field.checked;prefs();w.sound.unlock();w.sound.ui('pick')}
       }
       el.append(field);box.append(el)
    }
    input('Graphics','profile',[['auto','Automatic'],['standard','Standard'],['compact','Compact'],['mobile','Mobile']],setQuality)
    input('Render scale','scale',[['auto','Adaptive'],['1','100%'],['0.85','85%'],['0.7','70%'],['0.58','58%']])
    input('Frame rate','frameLimit',[['auto','Adaptive'],['30','30 Hz'],['60','60 Hz'],['90','90 Hz'],['120','120 Hz']])
    input('Display range','output',[['auto','Automatic'],['sdr','Standard (SDR)'],['hdr','High (HDR)']],setOutput)
    input('Field of view','fov',{min:36,max:71,step:1})
    input('Camera speed','sensitivity',{min:.45,max:2,step:.05})
    input('Stick dead zone','deadzone',{min:.04,max:.44,step:.02})
    input('Reduced motion','motion')
    input('Formation markers','marks')
    input('Battle captions','captions')
    input('Sound','sound')
    for(const [key,label] of [['volume','Master'],['music','Music'],['fx','Effects']])input(label,key,{min:0,max:1,step:.02})
    box.append(row(act('Key bindings',()=>this.keys(),'secondary','keyboard'),act('Done',()=>this.close(),'gold')))
  }
  keys(){
    const {world:w,prefs}=this.api
    const box=this.open('Key bindings',w.game.name)
    for(const [action,code] of Object.entries(keyDefaults)){
       const current=w.settings.keys[action]||code
       const b=act(keyName(current),()=>{
         b.textContent='Press a key'
         this.capture=key=>{
           const map={...keyDefaults,...w.settings.keys}
           const used=Object.entries(map).find(([k,v])=>k!==action&&v===key)
           if(key!=='Escape'&&key!=='Tab'&&!key.startsWith('Digit')&&!/Shift|Control|Meta|Alt/.test(key)){
             if(used)w.settings.keys[used[0]]=current
             w.settings.keys[action]=key;prefs()
           }
           this.keys()
         }
       },'key-button')
       const item=element('div',null,'setting')
       item.append(element('span',action.replace(/[A-Z]/g,c=>' '+c.toLowerCase())),b)
       box.append(item)
    }
    box.append(row(act('Reset',()=>{w.settings.keys={};prefs();this.keys()}),act('Done',()=>this.settings(),'gold')))
  }
  saves(){
    const {world:w,$,download,replay,restore,time}=this.api
    const box=this.open('Saves & replays',w.game.name)
    let found=0
    for(const [slot,label] of [['manual','Manual save'],['autosave','Autosave'],['last','Last battle'],['original','Original timeline'],['recovery','Recovery']]){
       const item=w.records[slot]
       if(!item)continue
       found++
       const held=element('div',null,'record')
       const seat=item.hud.seat
       const labelText=label+' · '+(w.game.armies[seat]?.name||'Observer')+' · '+time(item.hud.tick)
       held.append(element('h3',labelText))
       held.append(element('p',new Date(item.date).toLocaleString()))
       const line=row()
       if(!item.hud.outcome)line.append(act('Continue',()=>restore(item)))
       line.append(act('Replay',()=>replay(item)),act('Download',()=>download(item),'text-action','download'))
       held.append(line)
       box.append(held)
    }
    if(!found)box.append(element('p','Save a battle from the field menu or open a recording from this device.'))
    box.append(act('Open recording',()=>$('open-record').click(),'secondary','upload'))
  }
  outcome(item){
    const {world:w,menu,start,replay,time}=this.api
    const outcome=w.hud.outcome
    if(!outcome)return
    const winner=w.game.armies[outcome.winner]
    const title=winner?(outcome.winner===w.hud.seat?'Victory':winner.name+' prevails'):'Draw'
    const box=this.open(title,(w.mode==='replay'?'Replay':'Battle complete')+' · '+time(outcome.tick))
    if(winner){
      const seal=element('div',null,'result-crest')
      seal.innerHTML=shield(winner,61)
      box.append(seal)
    }
    const captions={time_limit:'Largest host at the time limit',last_banner:'Last banner on the field',draw:'No single banner holds the field'}
    box.append(element('p',captions[outcome.reason]))
    for(const [i,a] of w.game.armies.entries()){
       const n=outcome.active[i]
       const el=element('div',null,'tally');el.style.setProperty('--color',a.color)
       const bar=element('span',null,'score-line')
       bar.style.setProperty('--score',(n*100/w.hud.armies[i].total)+'%')
       el.append(element('span',a.name),bar,element('strong',n+' / '+w.hud.armies[i].total))
       box.append(el)
    }
    if(item){
       const moments=w.events.filter(e=>e.kind==='army.eliminated'||e.kind==='contest.started'||e.kind==='formation.state'||e.kind==='formation.rallied')
       const steps=element('details')
       steps.append(element('summary','Battle timeline'))
       for(const e of moments){
          const el=element('button',null,'moment')
          let desc
          const g=w.groups[e.group]
          if(e.kind==='army.eliminated')desc=w.game.armies[Number(e.detail)].name+' eliminated'
          else if(e.kind==='contest.started')desc=g.name+' meets '+w.groups[e.other].name
          else desc=g.name+' · '+(e.kind==='formation.rallied'?'rallied':e.detail)
          el.append(element('strong',time(e.tick)),element('span',desc))
          el.onclick=()=>replay(item,Math.max(0,e.tick-120))
          steps.append(el)
       }
       box.append(steps,act('Watch replay',()=>replay(item),'gold','replay'))
    }
    box.append(row(act('Restart',()=>start(w.hud.seat,w.hud.seed)),act('Main menu',menu)))
  }
}
