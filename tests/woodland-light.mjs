import {fixture} from './harness.mjs'
import {writeFile,readFile,mkdir} from 'node:fs/promises'
import {resolve,join} from 'node:path'
import {strict as check} from 'node:assert'
import {createHash} from 'node:crypto'
import {createRequire} from 'node:module'
const {PNG}=createRequire(import.meta.url)(join(process.env.NODE_LIB,'pngjs'))
// Regression against a frozen, plugin-free woodland distribution. The
// reference columns were measured before changing the player. No renderer
// code or geometry is modified by this test. --baseline permits the old seam.
const [dir,client,content,profile,dest,mode]=process.argv.slice(2)
check(dir&&client&&content&&dest&&['standard','compact'].includes(profile),
      'Use node tests/woodland-light.mjs root client content profile out [--baseline]')
const root=resolve(dir),out=resolve(dest),compact=profile==='compact'
const [width,height]=[1152,648]
const columns=[201,209,614,802,830,1127]
const rows={original:[319,320,322,321,322,322],pitched:[369,369,371,370,371,372],raised:[407,405,343,348,349,403]}
await mkdir(out,{recursive:true})
const hash=input=>createHash('sha256').update(input).digest('hex')
const expected='99683c6b4cbe2c8240707760246108e1ece74ab5b9ba5906d46bbe58740aa33f'
const proof={width,height,profile,client,player:hash(await readFile(join(root,client,'player_bg.wasm'))),rows:[]}
await fixture(async(page,errors)=>{
  proof.browser=page.context().browser().version()
  proof.start=await page.evaluate(async()=>{
      await Promise.all(meta.pages.slice(1).map(p=>load(p.id)))
      for(const [k,t] of [['camera',15],['camera',31],['camera',61],['travel',90]]){
        for(const [dt,input] of [[0,{[k]:1}],[2,{}]])g.command(JSON.stringify({action:'input',id:'i'+(t+dt),tick:t+dt,input}))
      }
      g.advance(8)
      return {camera:JSON.parse(g.game_camera(1)),digest:g.digest(),tick:g.tick()}
  })
  check.equal(proof.start.digest,expected)
  for(const [view,lift,pitch,extra] of [['original',0,0,{}],['pitched',0,1.7,{}],['raised',.68,0,{}],['sunOnly',0,0,{lights:[]}]]){
    const points=columns.map((x,i)=>[x,(rows[view]??rows.original)[i]])
    const row=await page.evaluate(async({lift,pitch,extra,width,height,points})=>{
      const camera={...JSON.parse(g.game_camera(1)),alpha:1,seconds:g.tick()/60,cut:true,clearGi:true,jitter:false,...extra}
      camera.eye[1]+=lift;camera.target[1]+=lift+pitch
      await draw({...camera,debug:4},2)
      const ids=await r.objectIds()
      await draw(camera,9)
      const info=JSON.parse(r.report()), [px,py]=info.internal
      const history=await r.diagnosticHistory(g)
      const half=a=>new Float16Array(a.buffer,a.byteOffset,a.byteLength/2)
      const src=half(history.input),hdr=half(history.output)
      const scale=height*.5/Math.tan(camera.fov*Math.PI/360)
      const depth=(i,x,y)=>hdr[4*i+3]/Math.hypot(1,(x+.5-width/2)/scale,(y+.5-height/2)/scale)
      const index=(x,y)=>Math.floor((y+.5)*py/height)*px+Math.floor((x+.5)*px/width)
      const l=(buf,i)=>.2126*buf[4*i]+.7152*buf[4*i+1]+.0722*buf[4*i+2]
      function at(x,y){
        const i=index(x,y),j=width*y+x
        return {id:ids[i],depth:depth(j,x,y),input:l(src,i),hdr:l(hdr,j)}
      }
      const samples=points.map(([x,y])=>{
        const a=at(x,y-1),b=at(x,y)
        return {x,y,a,b,delta:b.hdr-a.hdr,raw:b.input-a.input}
      })
      // Survey all comparable vertical pairs. Reconstruct camera-space
      // distance from the resolved radial depth, matching resolvedSamples.
      const scan={all:0,over:0,max:{x:0,y:0,delta:0},lines:[],tags:[]}
      const lines=new Uint16Array(height),tags=new Map()
      for(let y=1;y<height;++y)for(let x=0;x<width;++x){
        const i=index(x,y),k=index(x,y-1),id=ids[i]
        if(!id||ids[k]!==id||k===i)continue
        const j=y*width+x
        if(Math.abs(depth(j,x,y)-depth(j-width,x,y-1))>.01)continue
        scan.all++
        const d=l(hdr,j)-l(hdr,j-width)
        if(d>.02){
          scan.over++
          lines[y]++
          tags.set(id,(tags.get(id)??0)+1)
          if(d>scan.max.delta)scan.max={x,y,id,delta:d}
        }
      }
      scan.lines=Array.from(lines,(count,y)=>({count,y})).sort((a,b)=>b.count-a.count).slice(0,10)
      scan.tags=Array.from(tags).sort((a,b)=>b[1]-a[1]).slice(0,5)
      const probe=await r.probeField()
      let offset=0
      const fields=info.lighting.grids.map(grid=>{
        const n=grid[3]
        let valid=0
        for(let j=0;j<n;++j)if(probe[(offset+j)*36+19]>0)valid++
        offset+=n
        return {n,valid}
      })
      if(probe.length!==offset*36)throw Error("Unexpected probe layout")
      return {camera,samples,fields,scan,internal:info.internal,lighting:info.lighting,device:info.device,tick:g.tick(),digest:g.digest()}
    },{lift,pitch,extra,width,height,points})
    row.view=view
    check.equal(row.digest,expected)
    row.shots={}
    for(const [debug,label] of [[0,'color'],[1,'direct'],[2,'indirect']]){
      if(debug)await page.evaluate(async({camera,debug})=>draw({...camera,debug},5),{camera:row.camera,debug})
      const name=view+'-'+label+'.png',png=await page.screenshot({path:join(out,name)})
      const img=PNG.sync.read(png)
      const l=i=>.2126*img.data[i*4]+.7152*img.data[i*4+1]+.0722*img.data[i*4+2]
      const delta=points.map(([x,y])=>l(y*width+x)-l((y-1)*width+x))
      row.shots[label]={name,hash:hash(png),delta}
      console.log(view,label,delta.map(v=>v.toFixed(1)).join(' '))
    }
    console.log(view,row.fields,'ΔHDR',row.samples.map(s=>s.delta.toFixed(4)).join(' '),row.scan.lines.slice(0,2))
    proof.rows.push(row)
    await writeFile(join(out,'proof.json'),JSON.stringify(proof,null,2)+'\n')
  }
  check.deepEqual(errors,[])
  if(mode!=='--baseline')for(const row of proof.rows){
    const nearby=row.fields[1]
    check(nearby.valid>=0.8*nearby.n,'invalid nearby probes in '+row.view)
    for(const sample of row.samples){
      check(Math.abs(sample.delta)<0.01,'linear light step in '+row.view+' at x='+sample.x)
      if(!compact&&row.view==='original'){
        check.equal(sample.a.id,sample.b.id)
        check(Math.abs(sample.a.depth-sample.b.depth)<0.01)
      }
    }
  }
},{root,client,content,width,height,compact})
