// Geometry and contrast observations of the live DOM, with explicit uncertainty
// for gradient, video and canvas backdrops.
export function installUI() {
  const ids=new WeakMap(),nodes=new Map()
  function id(el){
    if(el.id)return el.id
    if(ids.has(el))return ids.get(el)
    const parts=[]
    let current=el
    while(current&&current.nodeType===1){
      if(current.id){parts.push('#'+current.id);break}
      const key=current.dataset?.ref||current.dataset?.id||current.getAttribute('name')
      const order=current.parentElement?[...current.parentElement.children].indexOf(current):0
      parts.push(current.localName+'['+(key||order)+']')
      current=current.parentElement
    }
    const result=parts.reverse().join('/').slice(-224)
    ids.set(el,result);return result
  }
  const roles={BUTTON:'button',A:'link',SELECT:'combobox',INPUT:'input',H1:'heading',H2:'heading',
    CANVAS:'game',DIALOG:'dialog',METER:'meter',PROGRESS:'progressbar',LABEL:'label',OUTPUT:'status'}
  const rgba=v=>v.match(/[\d.]+/g)?.map(Number)||[]
  const lum=rgb=>rgb.slice(0,3).map(v=>v/255).map(v=>v<=.04045?v/12.92:((v+.055)/1.055)**2.4)
    .reduce((v,k,i)=>v+k*[.2126,.7152,.0722][i],0)
  const zone=(r,scale=1)=>Object.fromEntries(['x','y','width','height'].map(k=>[k,Math.round(r[k]*scale*100)/100]))
  function contrast(node,style){
    const stack=[]
    for(let e=node;e&&e.nodeType===1;e=e.parentElement){
      const c=getComputedStyle(e)
      if(c.backgroundImage!=='none'||c.backdropFilter!=='none'||Number(c.opacity)<.999){
        return {ratio:null,reason:'image, filter or partially transparent ancestor'}
      }
      const paint=rgba(c.backgroundColor)
      if(paint.length<3)return {ratio:null,reason:'color model'}
      stack.push(paint)
      if((paint[3]??1)>=.999)break
    }
    if((stack.at(-1)?.[3]??1)<.999)return {ratio:null,reason:'background contains game pixels'}
    const bg=stack.reverse().reduce((d,s)=>d.map((v,i)=>s[i]*(s[3]??1)+v*(1-(s[3]??1))),[0,0,0])
    const fg=rgba(style.color)
    if(fg.length<3)return {ratio:null,reason:'unresolved text color'}
    const a=lum(bg),b=lum(bg.map((v,i)=>fg[i]*(fg[3]??1)+v*(1-(fg[3]??1))))
    return {ratio:Math.round((Math.max(a,b)+.05)/(Math.min(a,b)+.05)*100)/100,source:'computed sRGB'}
  }
  const selector='button,input,textarea,select,output,meter,a[href],progress,h1,h2,h3,dialog,[role],[tabindex],label,canvas,summary,p,li,img,svg[aria-label],[data-id],[data-key],.stat,body [id]'
  globalThis.__inspectUI=({hidden=false,limit=96,start=0,details=true}={})=>{
    const rows=[],viewport={width:innerWidth,height:innerHeight,dpr:devicePixelRatio,locale:document.documentElement.lang}
    const focus=document.activeElement
    const stack=[...document.querySelectorAll('dialog[open],[role=dialog],[aria-modal=true],main,section[id],[data-screen]')]
      .filter(el=>el.getClientRects().length&&getComputedStyle(el).visibility==='visible').map(el=>id(el))
    nodes.clear()
    for(const el of document.querySelectorAll(selector)){
      if(el.namespaceURI.includes('svg')&&el.localName!=='svg')continue
      const key=id(el)
      nodes.set(key,el)
      const rect=el.getBoundingClientRect()
      const css=getComputedStyle(el)
      const visible=!!(rect.width&&rect.height&&el.checkVisibility?.({visibilityProperty:true,opacityProperty:true})&&
        rect.right>0&&rect.left<innerWidth&&rect.top<innerHeight&&rect.bottom>0)
      if(!hidden&&!visible)continue
      const clips=[]
      if(rect.x<0||rect.y<0||rect.right>innerWidth+.1||rect.bottom>innerHeight+.1)clips.push('viewport')
      for(let p=el.parentElement;p&&p!==document.body;p=p.parentElement){
        const c=getComputedStyle(p),r=p.getBoundingClientRect()
        if((c.overflowX!=='visible'&&(rect.left<r.left-.5||rect.right>r.right+.5))||
           (c.overflowY!=='visible'&&(rect.top<r.top-.5||rect.bottom>r.bottom+.5)))clips.push(id(p))
      }
      const above=visible?document.elementFromPoint(rect.x+rect.width*.5,rect.y+rect.height*.5):null
      const hit=above&&(above===el||el.contains(above))
      const text=(el.getAttribute('aria-label')||el.labels?.[0]?.innerText||el.innerText||el.alt||'').trim()
      const role=el.role||roles[el.tagName]||'group'
      const row={id:key,role,text:text.slice(0,768),stringKey:el.dataset.i18n||el.dataset.key||null,visible,
        focus:focus===el,tabIndex:el.tabIndex,disabled:!!el.disabled||el.ariaDisabled==='true'||!!el.closest('[inert]'),
        bounds:zone(rect),physical:zone(rect,devicePixelRatio),clipped:clips,
        overflow:el.scrollWidth>el.clientWidth+1||el.scrollHeight>el.clientHeight+1,
        receivesPointer:!!hit,centerOccluder:above&&!hit?id(above):null,
        style:{background:css.backgroundColor,color:css.color,font:css.fontFamily,fontSize:css.fontSize,
          weight:css.fontWeight,lineHeight:css.lineHeight,pointerEvents:css.pointerEvents,opacity:css.opacity,
          zIndex:css.zIndex,visibility:css.visibility,display:css.display},
        contrast:visible&&text&&details?contrast(el,css):null,overlaps:[]}
      if(visible&&row.tabIndex>=0){
        for(const other of rows.filter(x=>x.visible&&x.tabIndex>=0)){
          const a=other.bounds,b=row.bounds
          const intersects=(Math.min(a.x+a.width,b.x+b.width)>Math.max(a.x,b.x)+.5&&
            Math.min(a.y+a.height,b.y+b.height)>Math.max(a.y,b.y)+.5)
          if(intersects&&!nodes.get(other.id)?.contains(el)){row.overlaps.push(other.id);other.overlaps.push(row.id)}
        }
      }
      rows.push(row)
      if(rows.length>=1500)break
    }
    return {viewport,screen:document.body.dataset.phase||document.body.dataset.mode,focus:focus?id(focus):null,stack,
      total:rows.length,start,rows:rows.slice(start,start+limit),next:rows.length>start+limit?start+limit:null,
      tabOrder:rows.filter(r=>r.tabIndex>=0&&!r.disabled&&r.visible).sort((a,b)=>(a.tabIndex||1e6)-(b.tabIndex||1e6)).map(r=>r.id)}
  }
  globalThis.__controlNode=({type,node})=>{
    globalThis.__inspectUI({hidden:true,details:false})
    const el=nodes.get(node)
    if(!el)throw Error('Unknown UI node')
    if(type==='activate'){el.click();return {direct:true}}
    if(type==='focus'){el.focus();return {focused:document.activeElement===el}}
    const r=el.getBoundingClientRect()
    return {x:r.left+r.width/2,y:r.top+r.height/2}
  }
}
