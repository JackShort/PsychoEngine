// Local score, wind, crowd beds and positional foley. Synthesized after a user gesture.
const clamp=(n,min,max)=>Math.min(max,Math.max(min,n))
export class Sound {
  constructor(settings){
    this.config=settings
    this.ctx=null
    this.mode='menu'
    this.started=false
    this.voices=new Set()
    this.lastTick=-1
    this.beat=0
    this.cues=0
    this.drops=0
    this.pack=0
    this.lastUI=0
  }
  settings(s){
    this.config=s
    if(!this.ctx)return
    const t=this.ctx.currentTime
    this.master.gain.setTargetAtTime(s.sound?s.volume:0,t,.053)
    this.music.gain.setTargetAtTime(s.music,t,.07)
    this.effects.gain.setTargetAtTime(s.fx,t,.07)
    this.ambient.gain.setTargetAtTime(s.fx*.58,t,.09)
    this.clicks.gain.setTargetAtTime(s.fx*.82,t,.02)
  }
  unlock(){
    if(!this.config.sound || !window.AudioContext || document.hidden)return
    if(this.ctx){
       if(this.ctx.state==='suspended')this.ctx.resume().catch(()=>{})
       return
    }
    try{
      const c=new AudioContext({latencyHint:'interactive'})
      this.ctx=c
      const mix=c.createDynamicsCompressor()
      mix.threshold.value=-17;mix.ratio.value=5;mix.knee.value=13;mix.attack.value=.009;mix.release.value=.29
      this.master=c.createGain();this.master.gain.value=.001
      this.master.connect(mix).connect(c.destination)
      for(const bus of ['ambient','music','effects','clicks']){this[bus]=c.createGain();this[bus].connect(this.master)}
      this.noise=c.createBuffer(1,Math.floor(c.sampleRate*3),c.sampleRate)
      const samples=this.noise.getChannelData(0)
      let n=14
      for(let i=0;i<samples.length;i++){
         n=(1664525*n+1013904223)>>>0
         samples[i]=n/2147483648-1
      }
      const impulse=c.createBuffer(2,Math.floor(c.sampleRate*1.19),c.sampleRate)
      for(let k=0;k<2;k++){
        const channel=impulse.getChannelData(k)
        for(let i=0;i<channel.length;i++)channel[i]=samples[i+k*12034]*Math.pow(1-i/channel.length,3.5)
      }
      this.reverb=c.createConvolver()
      this.reverb.buffer=impulse
      const wet=c.createGain();wet.gain.value=.185;this.reverb.connect(wet).connect(this.master)
      this.wind=this.bed(255,.074,.097)
      this.crowd=this.bed(738,.001,.263)
      this.rain=this.bed(2360,.001,.407)
      this.settings(this.config)
      this.ctx.resume().catch(()=>{})
      this.rebase()
      performance.mark('audio-created')
    }catch{this.config.sound=false}
  }
  bed(hz,level,frequency){
     const c=this.ctx
     const src=c.createBufferSource();src.buffer=this.noise;src.loop=true
     const f=c.createBiquadFilter();f.type='bandpass';f.frequency.value=hz;f.Q.value=.63
     const gain=c.createGain();gain.gain.value=level
     const lfo=c.createOscillator();lfo.frequency.value=frequency
     const mod=c.createGain();mod.gain.value=hz*.18;lfo.connect(mod).connect(f.frequency)
     lfo.start();src.connect(f).connect(gain).connect(this.ambient);src.start(0,hz%2)
     return gain
  }
  scene(mode){this.mode=mode;this.rebase()}
  suspend(){if(this.ctx?.state==='running')this.ctx.suspend().catch(()=>{})}
  rebase(){
     this.lastTick=-1;this.beat=0
     const c=this.ctx
     if(!c)return
     this.next=c.currentTime+.05
     for(const pulse of this.voices){if(pulse.bus!=='clicks')pulse.cancel(c.currentTime)}
     this.crowd.gain.setTargetAtTime(.001,c.currentTime,.2)
  }
  pulse(bus,form,hz,duration,peak,pan=0,delay=0,attack=.012,end=hz){
     const c=this.ctx
     if(!c||!this.config.sound||peak<.0004)return
     if(this.voices.size>48&&bus!=='clicks'){this.drops++;return}
     const t=c.currentTime+Math.max(.001,delay)
     const n=form==='noise'
     const node=n?c.createBufferSource():c.createOscillator()
     const env=c.createGain(),lr=c.createStereoPanner()
     lr.pan.value=clamp(pan,-1,1)
     if(n){
       node.buffer=this.noise;node.loop=duration>2
       const filter=c.createBiquadFilter();filter.type='bandpass';filter.frequency.value=hz;filter.Q.value=1.62
       node.connect(filter).connect(env)
     }else{
       node.type=form;node.frequency.setValueAtTime(hz,t);node.frequency.exponentialRampToValueAtTime(Math.max(end,14),t+duration)
       node.connect(env)
     }
     env.gain.setValueAtTime(.00001,t)
     env.gain.exponentialRampToValueAtTime(peak,t+attack)
     env.gain.setTargetAtTime(.00001,t+attack,(duration-attack)/5)
     env.connect(lr).connect(this[bus])
     if(bus==='effects')lr.connect(this.reverb)
     const pulse={bus,cancel:at=>{
       env.gain.cancelScheduledValues(at);env.gain.setTargetAtTime(.00001,at,.019)
       try{node.stop(at+.08)}catch{}
     }}
     this.voices.add(pulse)
     node.onended=()=>{this.voices.delete(pulse);node.disconnect();lr.disconnect()}
     node.start(t);node.stop(t+duration+.017)
     this.cues++
  }
  ui(kind){
     if(!this.ctx)return
     const c=this.ctx.currentTime
     if(c-this.lastUI<.067&&kind==='pick')return
     this.lastUI=c
     if(kind==='start'){
       this.pulse('clicks','sine',132,1.02,.239,0,0,.005,43)
       for(const f of [146.83,220,293.66])this.pulse('clicks','triangle',f,1.69,.066,0,.084,.094)
     }else if(kind==='reject'){this.pulse('clicks','triangle',152,.19,.091,0,0,.004,108)}
     else{
       this.pulse('clicks','noise',1644,.089,.133,0,.0,.001)
       this.pulse('clicks','sine',kind==='order'?373:624,.246,.046,0,.002,.001)
       this.pulse('clicks','sine',kind==='order'?554:943,.154,.018,0,.046,.002)
     }
  }
  where(w,id){
    const g=w.hud.groups[id]
    if(!g)return [0,.45]
    const [x,z]=g.p
    const cam=w.camera
    const projected=cam.project(x,1,z)
    const distance=Math.hypot(cam.eye[0]-x,cam.eye[1]-1,cam.eye[2]-z)
    return [projected?clamp(projected[0]/cam.width*2-1,-.92,.92):0,clamp(22/(distance+5),.16,1)]
  }
  events(events,w){
    if(!this.ctx||!this.config.sound)return
    for(const e of events){
       const [pan,v]=this.where(w,e.group)
       if(e.kind==='contest.started'){
          this.pulse('effects','noise',758,1.51,v*.195,pan,.0,.18)
          for(let i=0;i<5;i++)this.pulse('effects','sine',658+i*171,.343,v*.035,pan,.064*i,.002)
       }else if(e.kind==='formation.rallied'){
          for(const [i,f] of [220,294,330].entries())this.pulse('effects','triangle',f,.679,.068*v,pan,i*.184,.073)
       }else if(e.kind==='formation.state'&&e.detail==='routing'){
          this.pulse('effects','triangle',126,.49,v*.056,pan,.012,.15,101)
       }else if(e.kind==='match.ended'){
          for(const [i,p] of [146.83,220,293.66,369.99,440,587.33].entries())this.pulse('music','triangle',p,2.32,.12,0,i*.176,.119)
       }
    }
  }
  score(tension){
    const c=this.ctx.currentTime
    const beat=.536
    if(this.next<c-.22)this.next=c+.031
    while(this.next<c+.142){
       const n=this.beat,step=n%8,bar=Math.floor(n/8)%8
       const base=[73.416,65.406,54.999,73.416,73.416,87.307,65.406,54.999][bar]
       const delay=this.next-c
       if(step===0||step===4){
          for(const [i,r] of [1,2,3].entries()){
             this.pulse('music','triangle',base*r,3.72,.041-i*.006,i*.3-.28,delay,.672,base*r*.998)
          }
       }
       if(step%2===0||step===5){
          const f=base*[4,4,6,6,8,6,4.7568,6][step]
          this.pulse('music','sine',f,1.56,.056,.112,delay,.017)
          this.pulse('music','sine',f*1.999,.761,.019,-.123,delay,.007)
       }
       if(step===0||step===3||step===4||tension>.4&&step===7){
          this.pulse('music','sine',122,.433,.09+tension*.096,0,delay,.004,38)
          this.pulse('music','noise',132,.336,.076,-.171,delay,.007)
       }
       this.next+=beat;this.beat++
    }
  }
  tick(w,now){
     if(!this.ctx||!this.config.sound||!w.hud)return
     const groups=w.hud.groups
     const tension=groups.filter(g=>g.n&&g.contact).length/Math.max(groups.length,1)
     this.score(tension)
     if(w.hud.tick===this.lastTick)return
     this.lastTick=w.hud.tick
     const t=this.ctx.currentTime
     this.crowd.gain.setTargetAtTime(.015+tension*.223,t,.58)
     this.rain.gain.setTargetAtTime(.121*w.game.environment.rain,t,.21)
     if(now-this.pack<149)return
     this.pack=now
     let budget=4
     const audible=groups.map((g,i)=>[g,...this.where(w,i)]).sort((a,b)=>b[2]-a[2])
     for(const [g,pan,v] of audible){
        if(!g.n||g.goal.action==='hold'&&!g.contact)continue
        if(!budget--)break
        const hoof=g.k==='cavalry'
        const offset=(w.hud.tick%13)*.003+budget*.011
        const gain=v*(hoof?.113:.064)
        this.pulse('effects','noise',hoof?281:184,.124,gain*1.8,pan,offset,.005)
        this.pulse('effects','sine',hoof?137:111,.132,gain*.51,pan,offset,.006,62)
        if(g.contact&&budget===1){
          this.pulse('effects','noise',2345,.144,.091*v,pan,offset,.004)
          this.pulse('effects','sine',777+w.hud.tick%136,.277,.027*v,pan,offset,.007)
        }
     }
  }
}
