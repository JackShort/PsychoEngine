// A read-only evidence viewer. It loads the two original JPEGs at each tick.
// It is kept outside both exports and works directly from the capture folder.
import {writeFile} from 'node:fs/promises'
import path from 'node:path'

export async function review(folder,control,ocean){
  const entries=control.rows.flatMap((row,i)=>{
    if(!row.image)return []
    const other=ocean.rows[i]
    return [{name:row.image,tick:row.tick,shot:row.shot,ms:[row.gpuMs,other.gpuMs]}]
  })
  const ms=n=>Number.isFinite(n)?n.toFixed(2)+' ms':'unavailable'
  const titles=['Four waves','Ocean']
  const players=[control,ocean].map((report,i)=>`
    <figure><figcaption><strong>${titles[i]}</strong><span>GPU median ${ms(report.cost.p50)} · p95 ${ms(report.cost.p95)}</span></figcaption>
      <img width="${report.width}" height="${report.height}" alt="${titles[i]} capture">
      <footer><a href="${i?'ocean':'control'}/${report.profile}/capture.json">${report.build}</a><output></output></footer>
    </figure>`).join('')
  const profile=control.profile
  const page=`<!doctype html><html lang="en">
<meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>Tidewatch · ${profile}</title>
<style>
:root{color-scheme:dark;font:15px system-ui;color:#ecf4f6;background:#0d171d}
body{margin:auto;padding:4vmin;max-width:2360px}h1{font-size:clamp(1.6rem,4vw,3rem);margin:.2em 0}
small{color:#fac681;font-weight:650;letter-spacing:.12em;text-transform:uppercase}
section{display:grid;grid-template-columns:1fr 1fr;gap:20px}figure{margin:0;min-width:0}
figcaption,footer,nav{display:flex;align-items:center;gap:10px;flex-wrap:wrap;justify-content:space-between;padding:.8em 0}
strong{font-size:1.2rem}span,footer,p{color:#aac0cc}p{max-width:85ch;line-height:1.55}
img{width:100%;height:auto;display:block;background:#172730}a{color:#bed8e8;text-decoration-thickness:1px;text-underline-offset:4px}
nav{justify-content:flex-start}button{border:1px solid #435966;padding:.55em .9em;border-radius:5px;color:inherit;background:#182b35;font:inherit;cursor:pointer}
button:hover{border-color:#fac681}button.active,#play{background:#fac681;color:#141c20}
#play{min-width:6em;margin-right:8px}#stamp{margin-left:auto;font-variant-numeric:tabular-nums}
input{accent-color:#fac681;width:100%;margin:12px 0}
footer{font:13px ui-monospace,monospace}small,output{white-space:nowrap}
@media(max-width:800px){section{grid-template-columns:1fr;gap:0}body{padding:15px}#stamp{margin:0}footer,span{font-size:12px}}
</style>
<small>Sea trials · ${profile} · ${control.width} × ${control.height}</small>
<h1>Tidewatch</h1>
<section>${players}</section>
<input id="position" type="range" aria-label="Captured frame" min="0" max="${entries.length-1}" value="0">
<nav><button id="play">Play</button><button data-shot="bow">Bow</button>
<button data-shot="waterline">Waterline</button><button data-shot="stern">Stern</button><output id="stamp"></output></nav>
<p>Both views use the same hull path, lighting and camera. Follow spray at the rising bow, then look for fresh foam beside the transom and older foam farther aft. Ocean seed 255 was selected from 2,048 candidates to better match the prescribed hull motion. These images cannot establish physical accuracy.</p>
<p>${entries.length} captured pairs across nine seconds. Use Space for playback and the arrow keys to step through captured pairs. GPU durations exclude image capture. Display cadence depends on image decoding. <a href="route.json">Replay checks</a> · <a href="trial.json">Build records</a></p>
<script>
const frames=${JSON.stringify(entries)},profile='${profile}',hz=${control.hz}
const slider=document.querySelector('#position'),play=document.querySelector('#play')
const stamp=document.querySelector('#stamp'),shots=[...document.querySelectorAll('[data-shot]')]
const figures=[...document.querySelectorAll('figure')]
let index=0,timer,playing=false,token=0
function pause(){clearTimeout(timer);playing=false;play.textContent='Play'}
async function show(i){
  const serial=++token,start=performance.now()
  index=Math.min(frames.length-1,Math.max(0,i))
  slider.value=index
  const row=frames[index]
  const pair=['control','ocean'].map((kind,j)=>{
    const image=figures[j].querySelector('img').cloneNode(false)
    image.src=kind+'/'+profile+'/'+row.name
    return image
  })
  try{await Promise.all(pair.map(img=>img.decode()))}
  catch(error){if(serial===token){pause();stamp.textContent='Capture missing at tick '+row.tick}return}
  if(serial!==token)return
  figures.forEach((figure,j)=>{
    figure.querySelector('img').replaceWith(pair[j])
    figure.querySelector('output').textContent=Number.isFinite(row.ms[j])?'GPU '+row.ms[j].toFixed(2)+' ms':'GPU timing unavailable'
  })
  stamp.textContent='Tick '+row.tick+' · '+(row.tick/hz).toFixed(2)+' s · '+(index+1)+' / '+frames.length
  shots.forEach(b=>b.classList.toggle('active',b.dataset.shot===row.shot))
  if(!playing)return
  if(index===frames.length-1)return pause()
  const dt=(frames[index+1].tick-row.tick)*1000/hz
  timer=setTimeout(()=>show(index+1),Math.max(0,dt-(performance.now()-start)))
}
play.onclick=()=>{
  if(playing)return pause()
  playing=true
  play.textContent='Pause'
  show(index===frames.length-1?0:index)
}
slider.oninput=()=>{pause();show(Number(slider.value))}
shots.forEach(b=>b.onclick=()=>{pause();show(frames.findIndex(row=>row.shot===b.dataset.shot))})
document.onkeydown=e=>{
  if(e.code==='Space'&&!e.repeat){e.preventDefault();play.click()}
  if(e.key==='ArrowLeft'||e.key==='ArrowRight'){
    e.preventDefault();pause();show(index+(e.key==='ArrowRight'?1:-1))
  }
}
show(0)
</script></html>`
  await writeFile(path.join(folder,'review-'+profile+'.html'),page)
}
