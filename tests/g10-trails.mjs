// An independent moving-edge classifier. Track an old foreground color
// at fixed pixels and along the motion-vector history lookup. Only a strong
// change in the new input can become a candidate. An ID returning to the
// address cancels its track even if a later color resembles the old one.
export function installTrails(){
  const q=window.qa,{width:w,height:h}=q
  const curve=x=>Math.max(0,x)/(1+Math.max(0,x))
  const distance=(a,j,b,k)=>Math.max(
    Math.abs(curve(a[j])-curve(b[k])),
    Math.abs(curve(a[j+1])-curve(b[k+1])),
    Math.abs(curve(a[j+2])-curve(b[k+2])))
  const priorAddress=(i,frame)=>{
    const j=frame.f.jitter,p=frame.f.previousJitter
    const x=Math.round(i%w+w*((j[0]-p[0])*.5-frame.flow[2*i]))
    const y=Math.round(Math.floor(i/w)+h*((p[1]-j[1])*.5-frame.flow[2*i+1]))
    return x<0||x>=w||y<0||y>=h?-1:x+w*y
  }
  q.startTrails=projected=>{
    let old=new Map()
    const category=()=>({departures:0,highContrast:0,atFirst:0,atTwo:0,atThree:0,atFive:0,peak:0})
    const stats={cast:category(),arcade:category(),other:category(),examples:[],samples:0,outside:0}
    function advance(a,b){
      const next=new Map()
      for(let i=0;i<w*h;i++){
        const p=projected?priorAddress(i,b):i
        if(p<0){stats.outside++;continue}
        stats.samples++
        const tag=a.ids[p],to=b.ids[i],j=i*4
        const fresh=distance(b.src,j,b.display,j)
        function keep(from,kind,rgb,age,start){
          if(fresh<=.05||to===from||distance(rgb,0,b.src,j)<=.1||distance(rgb,0,b.display,j)>=fresh)return
          const v=stats[kind]
          if(age===1)v.atFirst++
          if(age===2)v.atTwo++
          if(age===3)v.atThree++
          if(age===5)v.atFive++
          v.peak=Math.max(v.peak,age)
          if(age>=5&&stats.examples.length<6)
            stats.examples.push({start,tick:b.f.tick,x:i%w,y:Math.floor(i/w),age,from,to,fresh})
          if(!next.has(i))next.set(i,[])
          next.get(i).push({from,kind,rgb,age,start})
        }
        if(fresh>.05&&old.has(p)){
          for(const v of old.get(p))keep(v.from,v.kind,v.rgb,v.age+1,v.start)
        }
        if(!tag||tag===to)continue
        const kind=q.cast.has(tag)?'cast':q.arcade.has(tag)?'arcade':'other',v=stats[kind]
        v.departures++
        if(distance(a.display,p*4,b.src,j)<=.1)continue
        v.highContrast++
        if(fresh>.05)keep(tag,kind,[a.display[4*p],a.display[4*p+1],a.display[4*p+2]],1,b.f.tick)
      }
      old=next
    }
    return {advance,stats}
  }
}
