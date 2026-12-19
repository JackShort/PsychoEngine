// Worker stand-in exclusively for browser presentation tests. It intentionally
// accepts the same public messages as runtime.mjs and is never shipped.
const send=(type,data={})=>postMessage({type,...data})
const simulation='fixture-v1'
const camera={eye:[0,2,5],target:[0,1,0],fov:60}
const matrix=new Float32Array([1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1])
let game,canvas,ctx,quality
let tape=[],carry=0,tick=0,x=0,y=0,points=0,hold=0,last={},events=[],outcome=null
function reset(){
  carry=tick=x=y=points=hold=0
  events=[];last={};outcome=null
}
const hud=()=>({tick,seed:1,seat:0,outcome,play:{
  camera,stats:{range:Math.floor(100-10*Math.abs(x)),collect:points,left:(5400-tick)/60,alt:Math.round(y)},
  markers:[{id:'one',position:[.34-x,.28-y,0],label:'North peak',distance:true,focus:true},
    {id:'two',position:[-1.8-x,-.72-y,0],color:'#ffb078'},{id:'three',position:[.67-x,-.18-y,0],shape:'bracket',color:'#ffb078',label:'Relay'}],
  prompt:hold?'Release to send':{label:'Send pulse',action:'pulse'},
  meter:hold?{label:'Power',value:(hold%72)/72,zone:[.65,.84]}:null,
  tension:Math.min(1,points*.15),callout:points?{title:'Signal received',body:points+' collected',duration:1800}:null
}})
function state(all){
  send('state',{hud:hud(),events,all})
  events=[]
}
function step(input){
  tick++
  x+=((input.moveX||0)+(input.lookX||0))*.01
  y+=((input.moveY||0)+(input.lookY||0))*.01
  if(input.pulse){
    if(!last.pulse){
      points++
      events.push({kind:'audio',tick,detail:JSON.stringify({cue:'signal',at:[2,1,0]})})
      events.push({kind:'haptic',tick,detail:JSON.stringify({strong:.6,weak:.3,ticks:12})})
    }
    hold++
  }else hold=0
  if(input.finish)outcome={winner:0,reason:'The signal reached its destination.',tick}
  last=input
}
function draw(){
  const {width:w,height:h}=canvas
  const gradient=ctx.createLinearGradient(0,0,0,h)
  gradient.addColorStop(0,'#192433');gradient.addColorStop(.35,'#678a9c')
  gradient.addColorStop(.66,'#e1b27e');gradient.addColorStop(1,'#2b3d45')
  ctx.fillStyle=gradient;ctx.fillRect(0,0,w,h)
  const sun=ctx.createRadialGradient(w*.733,h*.415,h*.085,w*.733,h*.415,h*.62)
  sun.addColorStop(0,'#fff7d4');sun.addColorStop(.013,'#ffc174af');sun.addColorStop(1,'#ffc78300')
  ctx.fillStyle=sun;ctx.fillRect(0,0,w,h)
  for(let j=0;j<5;j++){
    ctx.fillStyle=['#765e50a1','#50595df1','#324550','#18313c','#0a1a21'][j]
    ctx.beginPath()
    ctx.moveTo(0,h)
    for(let i=0;i<=w+2;i+=2){
      const a=i/w*18+j*9+x*2
      const z=Math.sin(a*.65)+.55*Math.sin(a*1.7)+.29*Math.sin(a*2.7)+.08*Math.sin(a*8.7)
      ctx.lineTo(i,h*(.56+j*.077+z*.041+y*.1))
    }
    ctx.lineTo(w,h);ctx.fill()
  }
}
onmessage=async({data:d})=>{
  switch(d.op){
    case 'init':
      game=await (await fetch('./fixture.json')).json()
      canvas=d.canvas;ctx=canvas.getContext('2d');quality=d.quality
      send('load',{amount:.7,caption:'Loading'})
      send('world',{game,initial:hud(),simulation,landmarks:[{components:{Transform:{translation:camera.eye},Camera:camera}}]})
      send('ready');break
    case 'frame':{
      if(canvas.width!==d.width||canvas.height!==d.height){canvas.width=d.width;canvas.height=d.height}
      if(!d.menu&&d.camera)throw Error('Player supplied a gameplay camera')
      if(d.speed&&!outcome){
        carry+=d.elapsed*60
        while(carry>=.999999&&!outcome){
          if(d.input)tape[tick]=d.input
          step(tape[tick]||{})
          carry-=1
        }
        state(false)
      }
      if(d.input?.recover){
        send('recovering',{tick})
        setTimeout(()=>send('recovered',{quality}),75)
        return
      }
      if(d.input?.fail)return send('error',{reason:'Worker interrupted'})
      draw()
      send('frame',{matrix,tick,sequence:d.sequence,worker:1.2,memory:2048})
      break
    }
    case 'save':send('snapshot',{id:d.id,hud:hud(),record:JSON.stringify({simulation,ticks:tick,tape})});break
    case 'reset':tape=[];reset();state(true);send('reset',{id:d.id});break
    case 'restore':{
      const r=JSON.parse(d.record)
      if(!Array.isArray(r.tape))return send('invalid',{id:d.id,reason:'recording_mismatch'})
      tape=r.tape;reset()
      while(tick<r.ticks)step(tape[tick]||{})
      state(true);send('restored',{id:d.id});break
    }
    case 'seek':
      reset()
      while(tick<d.tick)step(tape[tick]||{})
      state(true);send('seeked',{tick,id:d.id});break
    case 'quality':quality=d.quality;setTimeout(()=>send('recovered',{quality}),55);break
  }
}
