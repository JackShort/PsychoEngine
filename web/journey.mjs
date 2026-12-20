// Public player for a single-character level. All input, including dialogue,
// travels through the same recorded commands as the headless replay runner.
import {Sound} from './sound.mjs'
import {CameraRig} from './camera.mjs'
import {phone,webgpuIssue,failureText,watchViewport,outputOptions} from './support.mjs'
const $=id=>document.getElementById(id)
const camera=new CameraRig()
const build=document.querySelector('meta[name=build]').content
const keys=new Set()
const pressed=new Set()
const preferred=(()=>{try{return localStorage.getItem('game.renderer.profile')}catch{return null}})()
const quality=['compact','standard','mobile'].includes(preferred)?preferred:phone()?'mobile':innerWidth<700||navigator.hardwareConcurrency<=4?'compact':'standard'
// Mobile shares Compact's content, frame rate and display size, renders
// fewer internal pixels and leaves out the lens passes.
const compact=quality!=='standard'
const renderScale=quality==='mobile'?.75:compact?.8:.94
let worker,game,hud,sim,ready=false,pending=false,mode='loading',seq=0,stamp=0,width,height
let storage,saveData,notice,cut=true,follow=true,drag=null,lastReceipt='',dialogue='',lastDirection='',opId=0
let intro,stored,targetPos
const sound=new Sound({sound:false,volume:.77,music:.57,fx:.91})
function audioMode(on){
   sound.config.sound=on
   $('audio').textContent=on?'Sound on':'Sound off'
   $('audio').setAttribute('aria-pressed',String(on))
   sound.unlock();sound.settings(sound.config)
}
$('audio').onclick=()=>{audioMode(!sound.config.sound);sound.ui('pick')}
function playEvents(events,before,after){
  if(!sound.config.sound||!sound.ctx)return
  for(const e of events){
    if(e.kind==='dialogue.line')sound.ui('pick')
    if(e.kind==='ability.started')sound.pulse('effects','noise',376,.44,.33,0,0,.13)
    if(e.kind==='interaction.completed'||e.kind==='match.ended'){
      const notes=e.kind==='match.ended'?[293.66,440,587.33,739.99,880]:[440,659.25,880]
      for(const [i,hz] of notes.entries()){
        sound.pulse('music','sine',hz,2,.145,0,.13*i,.011)
        sound.pulse('music','triangle',hz/2,2.2,.047,0,.13*i,.036)
      }
    }
  }
  const step=Math.floor(after.walked/74)
  if(step>Math.floor(before.walked/74)){
    const pan=step%2?.12:-.12
    sound.pulse('effects','noise',403+step%5*27,.155,.18,pan,0,.009)
    sound.pulse('effects','sine',106,.114,.087,pan,0,.004,62)
  }
}
const current=()=>hud?.journey
const phase=name=>document.body.dataset.phase=mode=name
function post(op,args={},transfer=[]){worker?.postMessage({op,...args},transfer)}
function flash(text){
  $('status').textContent=text
  clearTimeout(notice);notice=setTimeout(()=>$('status').textContent='',2700)
}
function cover(heading,title,body,resumable=false,end=false){
  $('cover').hidden=false;$('guide').hidden=true;$('talk').hidden=true
  $('kicker').textContent=heading
  $('title').textContent=title
  $('blurb').textContent=body
  $('progress').hidden=true;$('actions').hidden=false
  $('resume').hidden=!resumable
  $('begin').hidden=mode==='paused'
  $('begin').textContent=end?'Play again':'Start journey'
  $('restart').hidden=mode!=='paused'
  $('tips').hidden=end
  if(mode==='paused')$('resume').focus()
}
function fail(message){
  phase('failure');ready=false
  const text=failureText(message,'Loading interrupted',400)
  cover('Unable to continue',text.title,text.message);document.body.dataset.reason=text.code
  $('begin').hidden=true;$('again').hidden=false
}
function menu(){
  phase('menu');cover('A journey',game.name,game.description,!!saveData)
}
function pause(){
  if(mode!=='playing')return
  stopWalking()
  phase('paused');cover('Paused',game.name,game.description,true)
}
function play(){
  sound.rebase()
  phase('playing');$('cover').hidden=true;$('guide').hidden=false;stamp=0;pending=false
  dialogue='';sync()
  if(!current().dialogue)$('world').focus()
}
function begin(){
  sound.unlock()
  keys.clear();lastDirection='';lastReceipt='';dialogue='';cut=true;follow=true
  phase('starting');post('reset',{seed:game.seed,seat:0,id:'start'})
}
function command(action,data={}){
   if(mode!=='playing'||hud.outcome)return
   const id='cmd-'+Date.now().toString(36)+'-'+(++opId)
   post('order',{id,command:{id,seat:0,action,...data}})
}
function use(){
   const prompt=current()?.prompt
   if(prompt)command('use',{entity:prompt.id})
   else flash('Move closer to interact')
}
function stopWalking(){
   keys.clear()
   if(lastDirection){command('hold');lastDirection=''}
}
function sync(){
  if(mode!=='playing')return
  const j=current()
  const required=j.goal.requires
  const complete=required.filter(id=>j.actor.completed.includes(id)).length
  const next=complete<required.length?j.choices.find(c=>required.includes(c.entity)&&!c.completed&&c.reason!=='prerequisite'):null
  const target=next||j.goal
  targetPos=target.position
  $('goal').querySelector('strong').textContent=target.name
  $('goal').querySelector('span').textContent=Math.ceil(target.distanceCm/100)+' m'+(required.length?'  ·  '+complete+' / '+required.length+' stops':'')
  $('bag').textContent=Object.entries(j.actor.inventory).map(([k,v])=>k.replaceAll('_',' ')+'  × '+v).join('     ')
  $('use').hidden=!j.prompt
  $('use').textContent=j.prompt?.prompt||''
  $('dash').disabled=j.actor.cooldown>0
  $('dash').textContent=j.actor.cooldown?'Dash · '+Math.ceil(j.actor.cooldown/60):'Dash'
  const r=hud.receipt
  if(r&&r.id!==lastReceipt){
      lastReceipt=r.id
      if(!r.accepted)flash(({invalid_goal:'That ground is out of reach',needs_item:'Missing an item',in_dialogue:'Choose a reply first',already_used:'Already complete'})[r.reason]||r.reason.replaceAll('_',' '))
  }
  const key=j.dialogue?JSON.stringify(j.actor.dialogue):''
  if(key!==dialogue){
      dialogue=key;keys.clear();lastDirection=''
      $('talk').hidden=!key;$('guide').hidden=!!key
      if(key){
          $('speaker').textContent=j.dialogue.name;$('line').textContent=j.dialogue.node.text
          $('choices').replaceChildren()
          for(const [i,choice]of j.dialogue.node.choices.entries()){
             const button=document.createElement('button');button.textContent=choice.label
             button.onclick=()=>command('choose',{target:i})
             if(!i)button.className='gold'
             $('choices').append(button)
          }
          $('choices').firstElementChild.focus()
      }else $('world').focus()
  }
  if(hud.outcome){
      const done=hud.outcome.winner===0
      phase('result')
      cover(done?'Journey complete':'Time is up',done?j.goal.name:game.name,done?j.goal.message:'You can try the journey again.',false,true)
  }
}
function onMessage({data:d}){
  switch(d.type){
   case 'load':$('progress').textContent=d.caption;break
   case 'world':{
       game=d.game;hud=d.initial;sim=d.simulation;camera.setup(d)
       const j=current()
       intro=d.landmarks.find(e=>e.components.Camera)?.components
       camera.follow=0;camera.current={x:j.position[0],z:j.position[1],yaw:0,pitch:.50,lift:1.13,r:9.7}
       camera.goal={...camera.current}
       storage='journey.'+game.id
       try{
          stored=localStorage.getItem(storage)
          if(stored&&JSON.parse(stored).simulation===sim)saveData=stored
       }catch{}
       $('blurb').textContent=game.description
       break
   }
   case 'ready':ready=true;break
   case 'state':
      if(!d.all&&mode==='playing')playEvents(d.events,current().actor,d.hud.journey.actor)
      hud=d.hud;sync();break
   case 'rejected':flash(d.reason||'Action unavailable');break
   case 'frame':{
      camera.matrix=d.matrix;pending=false
      if(mode==='loading')menu()
      if(mode==='playing'&&targetPos){
          const [x,z]=targetPos
          const a=camera.project(x,camera.ground(x,z)+2.9,z)
          const m=$('marker')
          m.hidden=!a||a[0]<4||a[1]<4||a[0]>innerWidth-4||a[1]>innerHeight-4
          if(!m.hidden){m.style.left=a[0]+'px';m.style.top=a[1]+'px'}
      }
      break
   }
   case 'reset':case 'restored':
      camera.goal.x=current().position[0];camera.goal.z=current().position[1]
      camera.current={...camera.goal};cut=true;play()
      break
   case 'invalid':menu();$('blurb').textContent='This save could not be restored. '+d.reason;break
   case 'snapshot':
       saveData=d.record
       try{localStorage.setItem(storage,d.record);flash('Journey saved')}
       catch{flash('Storage unavailable. Save kept for this tab.')}
       break
   case 'recovering':ready=false;flash('Restoring graphics');break
   case 'recovered':ready=true;pending=false;cut=true;stamp=0;break
   case 'notice':flash(d.text);break
   case 'skip':pending=false;break
   case 'error':fail(d.reason);break
  }
}
function direction(dt){
   const get=(...ids)=>Number(ids.some(k=>keys.has(k)))
   let x=get('KeyD','ArrowRight')-get('KeyA','ArrowLeft')
   let z=get('KeyS','ArrowDown')-get('KeyW','ArrowUp')
   let turn=get('KeyX')-get('KeyZ')
   const pad=navigator.getGamepads?.()?.[0]
   if(pad){
      const stick=i=>Math.abs(pad.axes[i]||0)>.2?pad.axes[i]:0
      x+=stick(0);z+=stick(1);turn+=stick(2)
      for(const i of [0,1,2,9]){
          if(!pad.buttons[i]?.pressed){pressed.delete(i);continue}
          if(pressed.has(i))continue
          pressed.add(i)
          if(i===9)pause()
          else if(i===1)command('cancel')
          else if(i===2)command('dash')
          else if(dialogue)$('choices').firstElementChild.click()
          else use()
      }
   }
   if(dialogue||mode!=='playing')return
   camera.goal.yaw+=turn*dt*1.88
   if(x||z){
      const yaw=camera.goal.yaw,c=Math.cos(yaw),s=Math.sin(yaw)
      const facing=[Math.round((x*c+z*s)*20)*50,Math.round((z*c-x*s)*20)*50]
      const key=facing.join('/')
      if(key!==lastDirection){command('walk',{facing});lastDirection=key}
   }else if(lastDirection)stopWalking()
}
function frame(t){
  requestAnimationFrame(frame)
  if(!ready||document.hidden||pending)return
  const dt=stamp?(t-stamp)/1000:0
  if(stamp&&dt<(mode!=='playing'||compact?.027:.013))return
  stamp=t
  const j=current()
  if(mode==='playing')direction(dt)
  let shot
  if((mode==='menu'||mode==='loading')&&intro){
      const [x,y,z]=intro.Transform.translation
      const portrait=innerHeight>innerWidth*1.14
      const target=portrait?[j.position[0],intro.Camera.target[1],intro.Camera.target[2]]:intro.Camera.target
      shot={eye:[x,y,z],target,fov:portrait?Math.min(80,intro.Camera.fov*1.42):intro.Camera.fov}
  }else{
      shot=camera.update(dt||.016,{hud:{groups:[{n:1,p:j.position}]}},0,t/1000,false)
  }
  pending=true
  post('frame',{sequence:++seq,width,height,camera:shot,selected:[],menu:mode==='menu',time:t/1000,cut,scale:renderScale,
      elapsed:Math.min(.2,dt),speed:mode==='playing'?1:0,rebuild:cut})
  cut=false
}
function resize(){
   camera.resize(innerWidth,innerHeight)
   const scale=Math.min(devicePixelRatio,(compact?1280:1920)/innerWidth,1080/innerHeight)
   width=Math.round(innerWidth*scale);height=Math.round(innerHeight*scale);cut=true
}
$('begin').onclick=begin;$('restart').onclick=begin;$('again').onclick=()=>location.reload()
$('resume').onclick=()=>{sound.unlock();if(mode==='paused')play();else if(saveData){phase('starting');post('restore',{id:'saved',record:saveData})}}
$('save').onclick=()=>post('save',{id:'user'})
$('back').onclick=()=>command('cancel')
$('pause').onclick=pause
$('dash').onclick=()=>command('dash')
$('stop').onclick=()=>{keys.clear();lastDirection='';command('hold')}
$('use').onclick=use
addEventListener('keydown',e=>{
   if(e.ctrlKey||e.altKey||e.metaKey)return
   if(e.code==='Escape'){if(mode==='paused')play();else if(dialogue)command('cancel');else pause();return}
   if(mode!=='playing'||e.repeat)return
   if(dialogue){
      const n=Number(e.key)
      if(n>=1&&n<=8)$('choices').children[n-1]?.click()
      return
   }
   if(e.code==='KeyE')use()
   else if(e.code==='Space'&&e.target.tagName!=='BUTTON'){e.preventDefault();command('dash')}
   else keys.add(e.code)
})
addEventListener('keyup',e=>keys.delete(e.code))
addEventListener('blur',stopWalking)
document.addEventListener('visibilitychange',()=>{stamp=0;if(document.hidden){pause();sound.suspend()}else sound.unlock()})
const canvas=$('world')
// One finger orbits the camera and a tap walks; two fingers pinch to zoom.
// A pinch never ends in a tap or an orbit jump: input resumes once every
// finger has lifted.
const fingers=new Map()
const spread=()=>{const [a,b]=fingers.values();return Math.max(1,Math.hypot(a.x-b.x,a.y-b.y))}
canvas.onpointerdown=e=>{
   if(mode!=='playing'||dialogue)return
   canvas.focus();canvas.setPointerCapture(e.pointerId)
   fingers.set(e.pointerId,{x:e.clientX,y:e.clientY})
   if(fingers.size===1)drag={id:e.pointerId,x:e.clientX,y:e.clientY,yaw:camera.goal.yaw,pitch:camera.goal.pitch}
   else if(fingers.size===2)drag={pinch:spread(),r:camera.goal.r,moved:true}
   else if(drag)drag.moved=true
}
canvas.onpointermove=e=>{
   if(!drag||!fingers.has(e.pointerId))return
   fingers.set(e.pointerId,{x:e.clientX,y:e.clientY})
   if(drag.pinch){
      if(fingers.size===2)camera.goal.r=Math.max(3,Math.min(24,drag.r*drag.pinch/spread()))
      return
   }
   if(drag.id!==e.pointerId)return
   const dx=e.clientX-drag.x,dy=e.clientY-drag.y
   if(Math.hypot(dx,dy)>5)drag.moved=true
   if(drag.moved){camera.goal.yaw=drag.yaw-dx*.007;camera.goal.pitch=Math.max(.13,Math.min(1.38,drag.pitch+dy*.006))}
}
const release=e=>{
   if(!fingers.delete(e.pointerId))return false
   if(fingers.size&&drag)drag.moved=true
   return true
}
canvas.onpointerup=e=>{
   const tap=drag&&!drag.moved&&drag.id===e.pointerId
   if(!release(e))return
   if(tap){
      const point=camera.ray(e.clientX,e.clientY)
      if(point)command('move',{point:point.map(x=>Math.round(x*100)),append:e.shiftKey})
   }
   if(!fingers.size)drag=null
}
canvas.onpointercancel=e=>{release(e);if(!fingers.size)drag=null}
// Read-only state for browser checks, like the other players' inspect().
export function inspect(){
   const {r:distance,yaw,pitch}=camera.goal
   return {build,phase:mode,quality,width,height,camera:{distance,yaw,pitch},fingers:fingers.size}
}
canvas.onwheel=e=>{e.preventDefault();camera.goal.r=Math.max(3,Math.min(24,camera.goal.r*Math.exp(e.deltaY*.002)))}
watchViewport(resize);resize()
try{
   const unsupported=webgpuIssue(canvas)
   if(unsupported)throw unsupported
   const surface=canvas.transferControlToOffscreen()
   worker=new Worker(new URL('./runtime.mjs',import.meta.url),{type:'module'})
   worker.onmessage=onMessage;worker.onerror=e=>fail(e.message)
   post('init',{canvas:surface,build,width,height,scale:renderScale,quality,renderer:outputOptions()},[surface])
   requestAnimationFrame(frame)
}catch(e){fail(e)}
