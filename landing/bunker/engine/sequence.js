import {combustion,scratchLink} from './combustion.js'

export function startSequence(build){
  const body=document.body
  const canvas=document.querySelector('#room'),still=document.querySelector('#still')
  const flight=document.querySelector('#flight'),loading=document.querySelector('output')
  const burn=document.querySelector('#burn'),plate=document.querySelector('#plate')
  const repo=document.querySelector('.repo')
  const drawing=repo.querySelector('.drawing')
  let drawLink,linkStart,linkIgnition
  const movie=flight.querySelector('video')
  const reduced=matchMedia('(prefers-reduced-motion: reduce)')
  function reignite(){
    if(!repo.hidden&&!reduced.matches)linkIgnition=performance.now()
  }
  repo.addEventListener('pointerenter',event=>{
    if(event.pointerType!=='touch')reignite()
  })
  repo.addEventListener('focus',()=>{
    if(repo.matches(':focus-visible'))reignite()
  })
  const visited='psychoengine.bunker.visited'
  history.scrollRestoration='manual'
  let returning=false
  try{returning=localStorage.getItem(visited)==='1'}catch{/* Storage is optional. */}
  const distance=()=>Math.max(1,document.documentElement.scrollHeight-innerHeight)
  scrollTo(0,returning?distance():0)

  let worker,busy=false,ready=false,sequence=0,lastStill=-1
  let loadingTimer,drawFire,preparing=false,lastPaint=0
  let fuse=0,ignitionAt=0,titleAt=0,attempt=0,playTimer
  const scene=()=>body.dataset.scene
  let shown=0
  function meter(n){
    const next=Math.min(ready?1:.96,n)
    if(next<=shown)return
    shown=next
    loading.style.setProperty('--progress',(12+88*shown)+'%')
  }
  function loaded(){
    if(ready)return
    clearTimeout(loadingTimer)
    ready=true
    meter(1)
    try{localStorage.setItem(visited,'1')}catch{/* Keep playing without persistence. */}
    setTimeout(()=>loading.classList.add('done'),310)
    setTimeout(()=>{
      loading.hidden=true
      canvas.dataset.phase='ready'
      sync()
    },655)
  }
  async function prepareFire(){
    if(preparing||drawFire||reduced.matches)return
    preparing=true
    try{
      await plate.decode()
      drawFire=combustion(burn,plate)
    }catch(error){
      console.warn('Keeping the still title',error)
    }
  }
  burn.addEventListener('webglcontextlost',event=>{
    event.preventDefault()
    burn.hidden=true
    drawFire=null
  })
  burn.addEventListener('webglcontextrestored',()=>{
    preparing=false
    prepareFire()
  })
  function viewport(){
    const units=Math.max(1,Math.min(120,Math.round(canvas.clientWidth*devicePixelRatio/16)))
    return {width:units*16,height:units*9,scale:1}
  }
  function showTitle(instant){
    clearTimeout(playTimer)
    attempt++
    movie.pause()
    // Keep the movie's last decoded frame under the flames to avoid a flash.
    plate.hidden=movie.ended
    flight.style.opacity=1
    body.classList.add('outside')
    titleAt=performance.now()-(instant?5500:0)
    body.dataset.scene=instant?'title':'lighting'
    repo.hidden=true
    if(!reduced.matches)prepareFire()
  }
  function play(){
    const id=++attempt
    body.dataset.scene='starting'
    playTimer=setTimeout(()=>showTitle(false),10000)
    movie.play().then(()=>{
      if(id!==attempt)return
      clearTimeout(playTimer)
      body.dataset.scene='playing'
    }).catch(()=>{if(id===attempt)showTitle(false)})
  }
  movie.onended=()=>{if(scene()==='playing')showTitle(false)}
  movie.onerror=()=>{if(scene()==='playing'||scene()==='starting')showTitle(false)}
  function reset(){
    clearTimeout(playTimer)
    attempt++
    movie.pause()
    if(movie.readyState)movie.currentTime=0
    flight.style.opacity=0
    burn.hidden=plate.hidden=repo.hidden=true
    body.classList.remove('outside')
    body.dataset.scene='room'
  }
  function sync(){
    const end=distance()
    fuse=scrollY>=end-1?1:Math.max(0,scrollY/end)
    if(!still.hidden)updateStill()
    if(scene()!=='room'){
      if(fuse>=.98)return
      reset()
    }
    if(fuse<1){
      returning=false
      return
    }
    if(returning||reduced.matches){
      showTitle(true)
      returning=false
    }else if(loading.hidden){
      if(movie.error)return showTitle(false)
      ignitionAt=performance.now()
      body.dataset.scene='blast'
    }
  }
  addEventListener('scroll',sync,{passive:true})
  addEventListener('resize',sync)
  reduced.addEventListener('change',()=>{
    if(reduced.matches){
      burn.hidden=drawing.hidden=true
      if(scene()!=='room')showTitle(true)
    }else if(scene()==='title')prepareFire()
  })
  function tick(now){
    requestAnimationFrame(tick)
    if(document.hidden)return
    if(scene()==='blast'&&now-ignitionAt>=240)play()
    if(scene()==='playing'){
      const t=movie.currentTime
      flight.style.opacity=Math.min(1,t/.18)
      if(t>=.18)body.classList.add('outside')
      if(t>2.2)prepareFire()
      if(t>=.18)return
    }
    if(scene()==='lighting'||scene()==='title'){
      const age=Math.max(0,(now-titleAt)*.001)
      if(age>=4&&scene()==='lighting')body.dataset.scene='title'
      if(repo.hidden&&loading.hidden&&age>=.5){
        linkStart=linkIgnition=now
        repo.hidden=false
        if(!reduced.matches)lastPaint=0
      }
      if(!reduced.matches&&now-lastPaint>=1000/30){
        if(drawFire){
          burn.hidden=false
          drawFire(age,age)
        }
        if(!repo.hidden){
          if(drawLink===undefined)drawLink=scratchLink(drawing,repo.querySelector('.label'))
          if(drawLink){
            drawing.hidden=false
            drawLink((now-linkStart)*.001,Math.max(0,now-linkIgnition)*.001,repo.matches(':hover,:focus-visible'))
          }
        }
        lastPaint=now
      }
      if(ready)return
    }
    if(!worker||busy||(!sequence&&canvas.dataset.phase!=='streaming'))return
    const camera={eye:[-.204,1.518,2.605],target:[-.23,-.025,-3.6],fov:63.48-1.8*fuse}
    const time=scene()==='room'?(now*.001)%1024:4096+Math.min(.25,Math.max(0,(now-ignitionAt)*.001))
    busy=true
    worker.postMessage({op:'frame',...viewport(),menu:true,elapsed:0,speed:0,
      time:reduced.matches ? .06 : time,camera,cut:sequence===0,sequence:++sequence})
  }
  function updateStill(){
    const i=Math.round(fuse*30)
    if(lastStill===i)return
    lastStill=i
    still.src='./bunker/room-'+i+'.webp'
  }
  function fallback(){
    clearTimeout(loadingTimer)
    worker?.terminate()
    worker=null
    canvas.hidden=true
    canvas.dataset.renderer='stills'
    still.hidden=false
    still.onload=loaded
    still.onerror=()=>{
      loading.hidden=true
      scrollTo(0,distance())
    }
    updateStill()
    if(still.complete&&still.naturalWidth)loaded()
  }
  function receive({data}){
    if(!worker)return
    switch(data.type){
      case 'load':meter(.06+.65*data.amount);break
      case 'ready':
        canvas.dataset.phase='streaming'
        meter(.73)
        break
      case 'statistics':
        if(ready)break
        const count=data.slots.filter(edge=>edge>=1024).length
        meter(.78+.07*count)
        if(count>=3)loaded()
        break
      case 'frame':
        canvas.dataset.frame=data.frame
        busy=false
        break
      case 'skip':case 'recovered':busy=false;break
      case 'error':fallback();break
    }
  }
  sync()
  requestAnimationFrame(tick)
  if(!navigator.gpu||!canvas.transferControlToOffscreen)return fallback()
  try{
    worker=new Worker('./'+build+'/app-'+build+'/runtime.mjs',{type:'module'})
    worker.onmessage=receive
    worker.onerror=fallback
    canvas.dataset.renderer='psychoengine'
    const size=viewport(),surface=canvas.transferControlToOffscreen()
    worker.postMessage({op:'init',build,canvas:surface,quality:'standard',...size},[surface])
    loadingTimer=setTimeout(fallback,25000)
  }catch{fallback()}
}
