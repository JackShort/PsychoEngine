// Inlined in the local review page. The model is inert, escaped JSON.
// Local relative URLs only. No player, network service or editing controls.
function page(){
  'use strict'
  const $=id=>document.getElementById(id)
  const data=JSON.parse($('data').textContent)
  const {rows,root,movies,sound,png,exr,passes}=data
  const rate=data.fps[0]/data.fps[1]
  const fmt=(n,d=2)=>Number.isFinite(n)?n.toLocaleString('en-US',{maximumFractionDigits:d}):'—'
  const pad=n=>String(n).padStart(6,'0')
  const set=(id,text)=>{$(id).textContent=text}
  const create=(name,parent,text)=>{
    const node=document.createElement(name)
    if(text!==undefined)node.textContent=text
    parent.appendChild(node)
    return node
  }
  const link=(parent,text,src)=>{
    const a=create('a',parent,text)
    a.href=src;a.target='_blank';a.rel='noopener noreferrer'
    return a
  }
  const detail=(container,label,value)=>{
    const row=create('div',container)
    create('dt',row,label)
    return create('dd',row,value)
  }
  const video=$('movie'),photo=$('photo'),source=$('source'),range=$('frame')
  const box=$('viewer'),frameLink=$('frameLink')
  document.title=data.title+' · Film review'
  set('title',data.title)
  set('mode',data.mode==='preview'?'Preview':data.preset==='master'?'Master':'Offline render')
  set('spec',data.width+' × '+data.height+'   /   '+fmt(rate,3)+' fps   /   '+fmt(rows.length,0)+' frames')
  set('optics',data.samples+(data.samples===1?' sample':' samples')+'   /   '+data.rays+' GI rays   /   '+data.shadows+' px shadows')
  box.style.aspectRatio=data.width+'/'+data.height
  const addOption=(text,value,disabled=false)=>{
    const o=create('option',source,text)
    o.value=value;o.disabled=disabled
  }
  let choice=null,current=0
  for(const [i,movie] of movies.entries()){
    const playable=Boolean(video.canPlayType(movie.format==='mp4'?'video/mp4; codecs="avc1.640028"':'video/webm; codecs="vp9"'))
    addOption(movie.width+' × '+movie.height+' · '+movie.format.toUpperCase(),String(i),!playable)
    if(choice===null&&playable)choice=String(i)
  }
  if(png)addOption('Source PNG','png')
  if(!png&&choice===null)addOption('No browser preview','none')
  source.value=choice??(png?'png':'none')
  const frameFile=(name,i)=>name==='png'?root+'png/'+pad(i)+'.png':name==='beauty'?root+'exr/'+pad(i)+'.exr':root+'passes/'+name+'/'+pad(i)+'.exr'
  const refs=[]
  for(const k of [...(png?['png']:[]),...(exr?['beauty']:[]),...passes]){
    refs.push([k,link($('planes'),k==='png'?'PNG':k==='beauty'?'Beauty EXR':k,'#')])
  }
  const values={}
  const measures=[['lens','Focal length',' mm',1],['focus','Focus',' m',2],['aperture','Aperture','',2],
    ['shutter','Shutter','°',1],['exposure','Exposure','×',3],['tick','Replay tick','',3],
    ['peak','Linear peak','',3],['clipped','Display clipping','%',3]]
  const target=rows.some(r=>r.follow)?detail($('camera'),'Camera target',''):null
  if(rows.some(r=>r.error!=null))measures.splice(2,0,['error','Focus error',' m',3])
  for(const [id,label] of measures)values[id]=detail($('camera'),label,'')
  const subject=$('subject'),mask=$('mask'),overlay=$('overlay'),lowest=$('lowest')
  const tracked=Array.from(new Set(rows.flatMap(row=>row.targets?.map(m=>m.id)??[])))
  const hasMasks=rows.some(r=>r.masks?.length)
  const hasTracks=tracked.length>0&&(png||movies.length>0)
  const guides=$('guides'),framing=$('framing')
  guides.setAttribute('viewBox','0 0 '+data.width+' '+data.height)
  $('tracking').hidden=!hasTracks
  for(const node of [lowest,$('overlayLabel'),$('legend'),$('visibility')])node.hidden=!hasMasks
  $('maskLink').hidden=!hasMasks
  for(const id of tracked){
    const item=create('option',subject,id)
    item.value=id
  }
  let minimum
  function measurements(){
    minimum=undefined
    for(const [i,row] of rows.entries()){
      const selected=items=>items?.filter(v=>v.id===subject.value).reduce((a,b)=>a&&a.weight>b.weight?a:b,null)
      row.target=selected(row.targets)
      row.mask=row.masks?.find(m=>m.id===subject.value&&m.shot===row.target?.shot)
      row.visible=row.mask?.visible
      if(Number.isFinite(row.visible)&&(minimum===undefined||row.visible<rows[minimum].visible))minimum=i
    }
    lowest.disabled=minimum===undefined
    lowest.textContent=minimum===undefined?'No samples':'Minimum · '+fmt(rows[minimum].visible*100,1)+'%'
  }
  function silhouette(row){
    const m=row.mask
    const ratio=m&&Number.isFinite(m.visible)?fmt(m.visible*100,1)+'% visible':m?.status||'Not sampled'
    set('visibility',ratio+(m?.blocker?' · Behind '+m.blocker:''))
    const link=$('maskLink')
    link.hidden=!m
    if(m)link.href=root+m.file
    else link.removeAttribute('href')
    overlay.disabled=!m||source.value!=='png'
    mask.hidden=overlay.disabled||!overlay.checked
    if(!mask.hidden)mask.src=root+m.file
  }
  function drawGuide(index){
    const info=$('guideInfo')
    subject.hidden=!(hasMasks||framing.checked)
    info.hidden=!framing.checked
    const active=rows[index].target
    guides.toggleAttribute('hidden',!framing.checked||!active)
    if(!framing.checked)return
    if(!active){
      info.textContent='No measurement for this subject in the selected frame'
      return
    }
    const w=data.width,h=data.height
    const rect=(id,bounds)=>{
      const shape=$(id)
      shape.style.display=bounds?'':'none'
      if(!bounds)return
      const [left,top,right,bottom]=bounds
      shape.setAttribute('x',left*w)
      shape.setAttribute('y',top*h)
      shape.setAttribute('width',Math.max(0,right-left)*w)
      shape.setAttribute('height',Math.max(0,bottom-top)*h)
    }
    rect('guideSafe',active.safe)
    rect('guideBounds',active.bounds)
    rect('guideVisible',active.visible)
    const label=[active.shot,active.status]
    const dot=$('guideAnchor'),trail=$('guideTrail')
    trail.style.display=dot.style.display=active.anchor?'':'none'
    if(active.anchor){
      const x=active.anchor[0]*w,y=active.anchor[1]*h
      dot.setAttribute('cx',x);dot.setAttribute('cy',y);dot.setAttribute('r',Math.min(w,h)*.009)
      label.push('Anchor '+fmt(x,1)+', '+fmt(y,1)+' px')
      // Trace just the last half-second of consecutive poses from this
      // shot. Never connect a sparse sample or a different binding.
      const path=[]
      for(let k=index;k>=Math.max(0,index-Math.ceil(rate/2));k--){
        const v=rows[k].target
        if(!v?.anchor||v.shot!==active.shot||v.entity!==active.entity||k<index&&rows[k].i+1!==rows[k+1].i)break
        path.push(v.anchor[0]*w+','+v.anchor[1]*h)
        if(rows[k].cut)break
      }
      trail.setAttribute('points',path.reverse().join(' '))
    }
    if(active.velocity)label.push(fmt(Math.hypot(...active.velocity),1)+' px/s')
    if(active.margin!=null)label.push('Safe margin '+fmt(Math.abs(active.margin)<1e-8?0:active.margin*100,1)+'%')
    info.textContent=label.join(' · ')
  }
  if(hasTracks)measurements()
  const chartData=[['light','Light','#f3c286'],['gi','Irradiance','#78cbb4']]
  if(hasMasks)chartData.push(['visible','Visible','#7ce5d7'])
  if(sound)chartData.push(['audio','Audio','#92b5e5'])
  const cuts=rows.map((r,index)=>index).filter(i=>!i||rows[i].cut||rows[i-1].shot!==rows[i].shot)
  const charts=[]
  let activeShot=-1
  const buttons=[]
  for(const i of cuts){
    const row=rows[i],button=create('button',$('cuts'))
    button.title=row.shot+' · '+row.timecode
    create('span',button,pad(row.i))
    create('b',button,row.shot)
    button.onclick=()=>seek(i)
    buttons.push([i,button])
  }
  $('marks').hidden=!data.markers.length
  for(const {index,label} of data.markers){
    const b=create('button',$('marks'))
    create('span',b,pad(rows[index].i))
    create('strong',b,label)
    b.onclick=()=>seek(index)
  }
  const replace=(k,v)=>Number.isFinite(v)?k==='visible'?fmt(v*100,1)+'%':k==='audio'?(v?fmt(20*Math.log10(v),1)+' dB':'Quiet'):fmt(v,4):'—'
  const plot=$('plot')
  for(const [k,label,color] of chartData){
    const line=create('div',plot)
    const name=create('label',line,label)
    name.style.color=color
    const canvas=create('canvas',line)
    canvas.title=label+' · choose a frame'
    const value=create('output',line)
    const render=()=>{
      const series=rows.map(r=>r[k])
      const unit=k==='audio'||k==='visible'
      const lo=unit?0:series.reduce((v,x)=>Number.isFinite(x)?Math.min(v,x):v,Infinity)
      const hi=unit?1:series.reduce((v,x)=>Number.isFinite(x)?Math.max(v,x):v,-Infinity)
      const dpr=Math.min(devicePixelRatio||1,2)
      const w=canvas.width=Math.max(1,Math.round(canvas.clientWidth*dpr))
      const h=canvas.height=Math.max(1,Math.round(canvas.clientHeight*dpr))
      const c=canvas.getContext('2d')
      const x=i=>(i+.5)*w/rows.length
      c.strokeStyle='#3b4147'
      c.lineWidth=1
      for(const i of cuts){
        c.beginPath();c.moveTo(i*w/rows.length,0);c.lineTo(i*w/rows.length,h);c.stroke()
      }
      c.strokeStyle=color
      c.fillStyle=color
      c.lineWidth=dpr*1.4
      c.beginPath()
      let next=0
      for(let i=0;i<rows.length;i++){
        const v=series[i]
        if(!Number.isFinite(v)){next=0;continue}
        const y=hi>lo?3+(h-6)*(1-(v-lo)/(hi-lo)):h*.5
        if(k==='audio')c.fillRect(i*w/rows.length,y,Math.max(.5,w/rows.length-1),h-y)
        else{
          if(!next||rows[i].cut||rows[i-1].i+1!==rows[i].i)c.moveTo(x(i),y)
          else c.lineTo(x(i),y)
          if(rows.length<100){
            c.fillRect(x(i)-2*dpr,y-2*dpr,4*dpr,4*dpr)
            c.globalAlpha=.25
            c.fillRect(x(i)-.5*dpr,y,dpr,h-y)
            c.globalAlpha=1
          }
          next=i+1
        }
      }
      c.stroke()
    }
    const point=e=>seek(Math.floor(e.offsetX/canvas.clientWidth*rows.length))
    canvas.onpointerdown=e=>{canvas.setPointerCapture(e.pointerId);point(e)}
    canvas.onpointermove=e=>{if(canvas.hasPointerCapture(e.pointerId))point(e)}
    charts.push({k,value,render})
  }
  const cursor=$('cursor')
  const audio=$('audio')
  let onFrame,prepareMix

  function show(i){
    current=i
    const row=rows[i]
    range.value=i
    range.setAttribute('aria-valuetext','Frame '+row.i+', '+row.timecode)
    set('timecode',row.timecode)
    set('index',pad(row.i))
    set('shot',row.shot)
    if(target)target.textContent=row.follow||'—'
    for(const [k,,unit,digits] of measures){
      const value=k==='clipped'&&row[k]!=null?row[k]*100:row[k]
      values[k].textContent=value==null?'—':(k==='aperture'?'ƒ/':'')+fmt(value,digits)+unit
    }
    for(const {k,value} of charts)value.textContent=replace(k,row[k])
    cursor.style.left=100*(i+.5)/rows.length+'%'
    frameLink.href=root+'frames/'+pad(row.i)+'.json'
    for(const [k,a] of refs)a.href=frameFile(k,row.i)
    const marker=cuts.findLastIndex(cut=>cut<=i)
    if(marker!==activeShot){
      if(activeShot>=0)buttons[activeShot][1].removeAttribute('aria-current')
      activeShot=marker
      buttons[activeShot][1].setAttribute('aria-current','true')
    }
    if(source.value==='png'){
      photo.src=frameFile('png',row.i)
      photo.alt=row.shot+' at '+row.timecode
    }
    if(hasMasks)silhouette(row)
    if(hasTracks)drawGuide(i)
    if(onFrame)onFrame(row,i)
    $('prev').disabled=i===0
    $('next').disabled=i===rows.length-1
  }
  function seek(i,sample){
    i=Math.min(rows.length-1,Math.max(0,i))
    if(!video.hidden){
      video.pause()
      video.currentTime=(i+.5)/rate
    }
    show(i)
    if(prepareMix)prepareMix(sample??rows[i].start)
  }
  function select(){
    const value=source.value
    video.pause()
    video.hidden=value==='png'||value==='none'
    photo.hidden=value!=='png'
    $('unavailable').hidden=value!=='none'
    if(!video.hidden){
      const selected=movies[Number(value)]
      if(png)video.poster=frameFile('png',rows[current].i)
      video.onloadedmetadata=()=>{if(current)video.currentTime=(current+.5)/rate}
      video.src=root+selected.file
    }
    show(current)
  }
  range.max=rows.length-1
  range.oninput=()=>seek(Number(range.value))
  $('prev').onclick=()=>seek(current-1)
  $('next').onclick=()=>seek(current+1)
  source.onchange=select
  subject.onchange=()=>{
    measurements()
    charts.find(item=>item.k==='visible')?.render()
    show(current)
  }
  overlay.onchange=()=>silhouette(rows[current])
  framing.onchange=()=>drawGuide(current)
  lowest.onclick=()=>{if(minimum!==undefined)seek(minimum)}
  for(const item of data.related){
    link($('related'),item.title+' · '+item.frames+' frames',item.url)
  }
  $('related').hidden=!data.related.length
  const follow=t=>{
    if(video.hidden||video.paused||video.seeking)return
    const i=Math.max(0,Math.min(rows.length-1,Math.floor(t*rate+.005)))
    if(i!==current)show(i)
  }
  if(video.requestVideoFrameCallback){
    const update=(t,meta)=>{follow(meta.mediaTime);video.requestVideoFrameCallback(update)}
    video.requestVideoFrameCallback(update)
  }else video.ontimeupdate=()=>follow(video.currentTime)
  video.onseeked=()=>{
    if(!video.hidden){
      const i=Math.max(0,Math.min(rows.length-1,Math.floor(video.currentTime*rate+.005)))
      if(i!==current)show(i)
    }
  }
  video.onended=()=>show(rows.length-1)
  video.onerror=()=>{
    if(video.hidden)return
    const next=Array.from(source.options).find((v,i)=>i>source.selectedIndex&&!v.disabled)
    if(next){source.value=next.value;select()}
  }
  new ResizeObserver(()=>charts.forEach(c=>c.render())).observe(plot)
  document.addEventListener('keydown',event=>{
    if(event.target.matches('select,input,video,audio')||event.altKey||event.metaKey||event.ctrlKey)return
    if(['ArrowLeft','ArrowRight'].includes(event.key)){
      event.preventDefault()
      seek(current+(event.key==='ArrowLeft'?-1:1))
    }
  })
  for(const name of ['manifest.json',...data.files])link($('files'),name,root+name)
  for(const movie of movies){
    const row=create('div',$('copies'))
    link(row,movie.format.toUpperCase()+' · '+movie.width+' × '+movie.height,root+movie.file)
    create('span',row,movie.codec+' / '+fmt(movie.duration,3)+' s / '+fmt(movie.bytes/2**20,1)+' MiB')
    link(row,'Decode report',root+movie.file+'.json')
  }
  $('deliveries').hidden=!movies.length
  $('sound').hidden=!sound
  if(sound){
    set('audioStats',fmt(sound.samples,0)+' stereo samples at '+fmt(sound.rate/1000,1)+' kHz · '+fmt(sound.clipped,0)+' clipped')
    audio.src=root+'mix.wav'
    audio.onplay=()=>video.pause()
    video.onplay=()=>audio.pause()
    const db=v=>v?fmt(20*Math.log10(v),1)+' dBFS':'Quiet'
    const {origin,cues,preRoll}=sound
    const choice=$('cueType'),prior=$('priorCue'),next=$('nextCue')
    $('cues').hidden=!cues.length
    set('leadIn',preRoll?fmt(preRoll,0)+' earlier triggers contribute to the mix history.':'')
    const types=new Map()
    for(const e of cues)types.set(e.cue,(types.get(e.cue)||0)+1)
    for(const [cue,count] of types){
      const option=create('option',choice,cue+' · '+fmt(count,0))
      option.value=cue
    }
    let list=cues,chosen,where=0
    // Binary search avoids scanning all scheduled cues on every video frame.
    const find=i=>{
      let lo=0,hi=list.length
      while(lo<hi){
        const k=(lo+hi)>>1
        if(list[k].index<i)lo=k+1
        else hi=k
      }
      return lo
    }
    prepareMix=sample=>{
      audio.pause()
      audio.currentTime=(sample-origin)/sound.rate
      set('audioStart','WAV cue · '+fmt(sample-origin,0))
    }
    $('fromFrame').onclick=()=>prepareMix(rows[current].start)
    onFrame=(row,i)=>{
      set('samples','Samples '+fmt(row.start,0)+' – '+fmt(row.end-1,0))
      set('channels','L  '+db(row.left)+'   /   R  '+db(row.right))
      if(!cues.length)return
      const first=find(i)
      if(chosen===undefined||list[chosen]?.index!==i)chosen=list[first]?.index===i?first:undefined
      where=chosen??first
      const event=list[chosen]
      prior.disabled=where===0
      next.disabled=where+(event?1:0)>=list.length
      set('cuePosition',event?fmt(chosen+1,0)+' / '+fmt(list.length,0):fmt(list.length,0)+' total')
      set('cueTitle',event?event.cue+' · '+fmt(event.sample,0)+'  (+'+fmt(event.sample-row.start,0)+')':'No matching cue on this frame')
      const details=event?[event.id,event.tick==null?null:'Tick '+event.tick,
        event.actor==null?null:'Actor '+event.actor,event.caption].filter(Boolean):[]
      set('cueDetails',details.join(' · '))
    }
    const jump=index=>{
      const event=list[index]
      if(!event)return
      chosen=index
      seek(event.index,event.sample)
    }
    next.onclick=()=>jump(where+(chosen===undefined?0:1))
    prior.onclick=()=>jump(where-1)
    choice.onchange=()=>{
      list=choice.value?cues.filter(e=>e.cue===choice.value):cues
      const index=find(current)
      jump(index===list.length?0:index)
    }
    prepareMix(origin)
  }
  $('evidence').hidden=!data.checks.length
  for(const [label,value,unit] of data.checks)detail($('evidenceRows'),label,fmt(value,2)+(unit||''))
  $('sheets').hidden=!data.gallery.length
  for(const {name,src} of data.gallery){
    const a=link($('gallery'),'',src)
    const img=create('img',a)
    img.alt=name;img.loading='lazy';img.src=src
    create('span',a,name)
  }
  set('note',fmt(rows.length,0)+' frame receipts · '+fmt(data.ticks,0)+' replay ticks')
  set('identity',data.plan+'  /  Build '+data.build+'  /  Take '+data.take)
  select()
}

const markup=`<!doctype html>
<html lang="en">
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src 'self' file: data:; media-src 'self' file:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; base-uri 'none'">
<title>Film review</title>
<style>
:root{color-scheme:dark;--bg:#101317;--surface:#181d22;--line:#30363d;--soft:#a7b2bc;--ink:#f3f5f6;--gold:#f3c286;--num:ui-monospace,"SF Mono",monospace}
*{box-sizing:border-box}
[hidden]{display:none!important}
body{margin:0;background:var(--bg);color:var(--ink);font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;font-variant-numeric:tabular-nums}
main{width:min(1440px,94vw);margin:0 auto;padding:32px 0 40px}
h1,h2,h3,p,dl,dd{margin:0}
h1{font-weight:510;letter-spacing:-.038em;font-size:clamp(28px,3.3vw,48px);line-height:1.12;margin:7px 0 0}
h2{font-size:19px;letter-spacing:-.025em;font-weight:530;margin-bottom:13px}
header{display:flex;justify-content:space-between;gap:20px;align-items:flex-end;margin:0 0 24px}
.tag{font-size:11px;text-transform:uppercase;letter-spacing:.18em;color:var(--gold);font-weight:580}
.tag i{width:14px;height:1px;display:inline-block;position:relative;top:-.32em;background:var(--gold);margin:0 7px}
#spec,#optics{white-space:pre;font:13px/1.8 var(--num);text-align:right}
#optics,dt,footer,#copies span,#audioStats{color:var(--soft)}
button,select{border:1px solid var(--line);border-radius:6px;background:var(--surface);color:inherit;font:inherit;cursor:pointer}
button:disabled{opacity:.38;cursor:default}
button:hover:not(:disabled),select:hover{border-color:var(--soft)}
button:focus-visible,a:focus-visible,select:focus-visible,input:focus-visible{outline:2px solid var(--gold);outline-offset:3px}
a{color:var(--gold);text-decoration:underline;text-decoration-color:#b7825266;text-underline-offset:.26em}
a:hover{text-decoration-color:currentColor}
#theater{display:grid;grid-template-columns:minmax(0,1fr) clamp(258px,23vw,320px);align-items:start;gap:26px}
#viewer{position:relative;display:grid;place-items:center;background:#050607;overflow:hidden;border-radius:9px}
video,#photo{width:100%;height:100%;object-fit:contain;display:block}
#unavailable{padding:15px}
#mask{position:absolute;inset:0;width:100%;height:100%;object-fit:contain;pointer-events:none;opacity:.68;filter:url(#matte)}
#tracking{display:flex;align-items:center;flex-wrap:wrap;gap:8px 14px;margin-top:14px;font-size:13px}
#tracking select,#tracking button{font:12px var(--num);padding:7px 10px;max-width:100%}
#guideInfo{font:12px/1.6 var(--num);color:var(--soft);overflow-wrap:anywhere}
#guides{position:absolute;inset:0;width:100%;height:100%;pointer-events:none;fill:none;stroke:#f6c784;stroke-width:1.5px;filter:drop-shadow(0 0 2px #1e1e1e)}
#guides>*{vector-effect:non-scaling-stroke}
#guideSafe{stroke:#f4f6f8aa;stroke-width:1px;stroke-dasharray:7 5}
#guideVisible{stroke:#6df2db;stroke-dasharray:4 3}
#guideTrail{stroke:#fff4cf;stroke-linejoin:round}
#guideAnchor{fill:#f6c784;stroke:#222}
#tracking label{display:flex;align-items:center;gap:5px;color:var(--soft)}
#tracking input{accent-color:var(--gold)}
#visibility{max-width:100%;overflow-wrap:anywhere;color:var(--soft);font:12px var(--num)}
#related{display:flex;flex-wrap:wrap;gap:14px 26px;margin-top:13px}
#legend{font-size:12px;display:flex;align-items:center;gap:5px}
#legend i{display:inline-block;width:8px;height:8px;border-radius:100%;background:#54e4ce}
#legend i:last-child{background:#ff655d;margin-left:6px}
#transport{margin-top:13px;display:flex;align-items:center;gap:10px}
#transport button{font-size:18px;padding:0;width:33px;height:33px;flex:none}
input[type=range]{accent-color:var(--gold);margin:0;min-width:0;width:100%;cursor:pointer}
#timecode,#index,.number{font-family:var(--num)}
#timecode{font-size:16px}
#index{font-size:12px;color:var(--soft)}
aside{min-width:0}
#source{padding:8px 12px;width:100%;font:13px var(--num)}
#shot{font-size:23px;letter-spacing:-.03em;margin:15px 0 10px;overflow-wrap:anywhere}
dl>div{display:flex;justify-content:space-between;gap:.5em;padding:6px 0;border-top:1px solid var(--line)}
dd{font:13px/1.6 var(--num);min-width:0;max-width:60%;overflow-wrap:anywhere;text-align:right}
#planes,#files{display:flex;gap:6px 16px;flex-wrap:wrap}
#planes{margin-top:12px;font-size:13px}
#cuts{display:flex;gap:6px;margin:20px 0 18px;overflow-x:auto;padding:4px}
#cuts button{text-align:left;padding:10px 14px;flex:1 0 120px;display:flex;gap:8px;align-items:center}
#cuts b{font-weight:520;white-space:nowrap}
#cuts span{font:11px var(--num);color:var(--soft)}
#cuts button[aria-current]{border-color:#987044;background:#322a20;color:var(--gold)}
#cuts button[aria-current] span{color:inherit}
#marks{display:flex;align-items:center;gap:4px 20px;overflow-x:auto;padding:5px 0 0}
#marks button{display:flex;align-items:center;gap:9px;padding:8px 4px;border:0;border-radius:0;background:transparent;text-align:left;white-space:nowrap}
#marks button:hover strong{text-decoration:underline;text-underline-offset:.25em}
#marks button:before{display:block;content:"";width:7px;height:7px;transform:rotate(45deg);background:var(--gold)}
#marks span{font:11px var(--num);color:var(--soft)}
#marks strong{font-weight:470}
#plot{--side:98px;position:relative;margin:0;overflow:hidden;background:#12171b;border-block:1px solid var(--line)}
#plot>div{display:grid;align-items:center;grid-template-columns:var(--side) minmax(0,1fr) var(--side)}
#plot>div+div{border-top:1px solid #292e33}
canvas{width:100%;height:48px;display:block;cursor:crosshair;touch-action:pan-y;background:linear-gradient(transparent 49%,#252c30 50%,transparent 51%)}
#plot label{font-size:12px;padding-left:8px}
#plot output{font:12px var(--num);text-align:right;padding-right:8px}
#markers{position:absolute;inset:0 var(--side);pointer-events:none}
#cursor{display:block;position:absolute;top:0;bottom:0;width:1px;background:#eff6ff;box-shadow:0 0 6px #fff8}
.columns{display:grid;grid-template-columns:1fr 1fr;gap:40px;margin-top:30px}
#files{margin-top:12px;font:13px/2 var(--num)}
#copies>div{display:flex;flex-wrap:wrap;gap:4px 14px;padding:10px 0;border-top:1px solid var(--line)}
#copies span{margin-right:auto}
#copies a:last-child{font-size:13px}
#sound,#sheets,#evidence{margin-top:26px}
#evidenceRows{display:grid;gap:0 36px;grid-template-columns:repeat(auto-fit,minmax(min(292px,100%),1fr))}
audio{width:100%;display:block;margin-top:16px;height:39px}
#sound h2{margin-bottom:8px}
#mix{display:grid;grid-template-columns:1fr 1fr;gap:40px}
#mix>div{min-width:0}
#mix p{color:var(--soft);overflow-wrap:anywhere}
#mix .line{display:flex;gap:8px 16px;flex-wrap:wrap;align-items:center;margin-top:12px}
#mix .line button,#mix .line select{padding:6px 10px;max-width:100%;font-size:13px}
#mix select{min-width:112px;flex:1}
#mix output,#channels,#samples{white-space:pre-wrap;font:12px/1.6 var(--num);color:var(--soft)}
#mix #cueTitle{color:#bcd6f5;font:13px/1.6 var(--num);margin:12px 0 3px}
#mix #cueDetails,#leadIn{font-size:13px}
#levels{display:flex;flex-wrap:wrap;gap:6px 24px;margin-top:10px}
#audioStart{margin-right:auto}
#cuePosition{margin-left:auto}
#gallery{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(290px,100%),1fr));gap:20px}
#gallery img{display:block;border-radius:6px;background:#07090a;object-fit:cover;object-position:top;width:100%;aspect-ratio:16/9;margin-bottom:8px}
footer{margin-top:34px;padding-top:16px;border-top:1px solid var(--line);font-size:12px}
#identity{overflow-wrap:anywhere;font:11px/1.7 var(--num);margin-top:8px}
@media(max-width:880px){
main{padding-top:20px}
header{display:block;margin-bottom:15px}
#spec,#optics{font-size:11px;text-align:left}
#spec{margin-top:10px}
#theater,.columns,#mix{grid-template-columns:1fr;gap:20px}
#source{float:right;width:auto;max-width:57%;padding:8px 6px;font-size:11px}
#shot{margin:0 0 12px}
#camera{clear:both;display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:0 18px;font-size:13px}
#cuts{margin-top:12px}
}
@media(max-width:520px){
#camera{gap:0 12px;font-size:11px}
dd{font-size:10px}
#shot{font-size:19px}
#plot{--side:72px}
#plot label,#plot output{font-size:10px;padding:3px}
#timecode{font-size:12px}
#index{display:none}
#transport{gap:7px}
#cuts button{flex-basis:95px;display:grid;gap:2px;padding:6px 9px}
}
</style>
<main>
<header><div><div class="tag">Film review<i></i><span id="mode"></span></div><h1 id="title"></h1></div>
<div><p id="spec"></p><p id="optics"></p></div></header>
<section id="theater" aria-label="Film and camera">
<div>
<svg width="0" height="0" aria-hidden="true" style="position:absolute"><defs>
<filter id="matte" x="0" y="0" width="100%" height="100%" color-interpolation-filters="sRGB">
<feColorMatrix values="1 -.67 0 0 0  .396 .498 0 0 0  .365 .443 0 0 0  1 0 0 0 0"/>
</filter></defs></svg>
<div id="viewer"><video id="movie" controls playsinline preload="metadata" hidden></video><img id="photo" hidden alt=""><img id="mask" hidden alt="">
<svg id="guides" aria-hidden="true" preserveAspectRatio="none" hidden>
<rect id="guideSafe"/><rect id="guideBounds"/><rect id="guideVisible"/>
<polyline id="guideTrail"/><circle id="guideAnchor"/>
</svg>
<span id="unavailable" hidden>No browser image in this plan. Open the source files below.</span></div>
<div id="transport"><button type="button" id="prev" aria-label="Previous frame">‹</button><button type="button" id="next" aria-label="Next frame">›</button>
<input type="range" id="frame" value="0" min="0" aria-label="Film frame"><span id="index"></span><span id="timecode"></span></div>
<div id="tracking" hidden>
<select id="subject" aria-label="Tracked subject"></select>
<button type="button" id="lowest"></button>
<label id="overlayLabel"><input type="checkbox" id="overlay" checked>Overlay</label>
<label><input type="checkbox" id="framing">Framing guides</label>
<span id="legend"><i></i>Visible<i></i>Blocked</span>
<a id="maskLink" target="_blank" rel="noopener noreferrer">Mask</a>
<output id="visibility"></output>
<output id="guideInfo"></output>
</div>
</div>
<aside><select id="source" aria-label="Viewing copy or original PNG"></select>
<h2 id="shot"></h2>
<dl id="camera"></dl>
<div id="planes"><a id="frameLink" target="_blank" rel="noopener noreferrer">Frame receipt</a></div>
</aside>
</section>
<nav id="cuts" aria-label="Jump to a shot"></nav>
<section id="plot" aria-label="Light, irradiance and audio over time"><span id="markers"><b id="cursor"></b></span></section>
<nav id="marks" aria-label="Sequence markers"></nav>
<div class="columns">
<section><h2>Source files</h2><p id="note"></p><div id="files"></div></section>
<section id="deliveries"><h2>Viewing copies</h2><div id="copies"></div></section>
</div>
<section id="sound"><div id="mix">
<div><h2>Original mix</h2><p id="audioStats"></p>
<div id="levels"><span id="samples"></span><span id="channels"></span></div>
<audio id="audio" controls preload="metadata"></audio>
<div class="line"><output id="audioStart"></output><button type="button" id="fromFrame">Cue WAV to frame</button></div>
<p id="leadIn"></p></div>
<div id="cues"><h2>Scheduled cues</h2>
<div class="line"><select id="cueType" aria-label="Filter cues by name"><option value="">All cues</option></select>
<button type="button" id="priorCue" aria-label="Previous cue">Previous</button>
<button type="button" id="nextCue" aria-label="Next cue">Next</button><output id="cuePosition"></output></div>
<p id="cueTitle"></p><p id="cueDetails"></p></div>
</div></section>
<section id="evidence"><h2>Verification</h2><dl id="evidenceRows"></dl><nav id="related" aria-label="Alternate camera reviews"></nav></section>
<section id="sheets"><h2>Inspection sheets</h2><div id="gallery"></div></section>
<footer>Local review reads the frame receipts and links to the original media. Run <code>film.verify</code> to recheck all image and audio files.<p id="identity"></p></footer>
<noscript>Enable JavaScript for this local film review.</noscript>
</main>
<script type="application/json" id="data">__REVIEW_DATA__</script>
<script>__REVIEW_CODE__</script>
</html>`

export function reviewHtml(data){
  const json=JSON.stringify(data).replaceAll('<','\\u003c').replaceAll('>','\\u003e').replaceAll('&','\\u0026')
  return markup.replace('__REVIEW_CODE__',()=> '('+page.toString()+')()').replace('__REVIEW_DATA__',()=>json)
}

