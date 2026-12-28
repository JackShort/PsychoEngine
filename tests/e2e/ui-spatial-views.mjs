// scripts/with-env node tests/e2e/ui-spatial-views.mjs --content=bench-courtyard
// Shoot into clear sky and compare the actual projected UI layer for two
// cameras. Split-screen has one shared HUD, a headset has a panel per eye.
import assert from 'node:assert/strict'
import {fixture} from '../runtime/harness.mjs'
const opts=Object.fromEntries(process.argv.slice(2).map(a=>a.replace(/^--/,'').split('=')))
const width=320,height=192
await fixture(async(page,errors)=>{
  const result=await page.evaluate(async({width,height})=>{
    r.interface_load(await fetchItem('interface.pui'))
    r.interface_apart=true
    const digest=g.digest()
    const viewport={size:[width,height],scale:1,pixelRatio:1,locale:'en'}
    const camera={eye:[0,50,0],target:[0,50,-6],fov:50,scale:1,
      alpha:1,seconds:0,cut:true,clearGi:true,jitter:false}
    const rects=[[0,0,.5,1],[.5,0,.5,1]]
    const split=rects.map((rect,i)=>({eye:[i-.5,50,0],target:[i-.5,50,-6],rect,fov:50}))
    const eyes=rects.map((rect,i)=>({position:[i ? .032 : -.032,0,0],rect,
      orientation:[0,0,0,1],tangents:[-.5,.5,-.6,.6]}))
    const panel={space:'xr',center:[0,0,-2],orientation:[0,0,0,1],width:2,
      height:1.2,curvatureRadius:2,segments:8,depth:'always',twoSided:true}
    const root=children=>[{tag:'screen',props:{id:'root'},children}]
    const hud={tag:'box',props:{id:'hud'}}
    const world={tag:'marker',props:{id:'anchor',world:[-.3,50,-3]}}
    const button={tag:'button',props:{id:'resume',onPress:'play'}}
    const css='screen{width:100%;height:100%;} marker{position:absolute;width:14px;height:14px;background:#ff0000;} box{position:absolute;left:8px;top:8px;width:16px;height:16px;background:#00ff00;} button{position:absolute;left:112px;top:68px;width:96px;height:56px;background:#0000ff;}'
    const paint=async(over,children,diegetic=null,events=[])=>{
      r.interface_frame(JSON.stringify({css,pieces:root(children),diegetic,viewport,timeMs:16,events}))
      if(!r.draw(g,JSON.stringify({...camera,...over})))throw Error('no frame')
      r.interface_layer(g,1,true)
      const pixels=await r.interface_pixels()
      const n=[0,0,0,0,0,0],s=[0,0,0,0,0,0]
      for(let i=0;i<pixels.length;i+=4){
        const x=i/4%width
        if(!pixels[i+3])continue
        for(let c=0;c<3;c++)if(pixels[i+c]>128){
          const slot=c+(x<width/2?0:3)
          n[slot]++;s[slot]+=x+.5
        }
      }
      const feedback=JSON.parse(r.interface_feedback())
      return {n,x:s.map((sum,i)=>sum/n[i]||null),input:feedback.input,errors:feedback.errors}
    }
    const pair=await paint({views:split},[hud,world])
    const reversed=await paint({views:split.map((_,i)=>({...split[1-i],rect:rects[i]}))},[hud,world])
    const bare=await paint({stereo:eyes},[hud,world])
    const menu=await paint({stereo:eyes},[button],panel)
    const pointed=await paint({stereo:eyes},[button],panel,[
      {type:'pointerdown',id:1,device:'xr-controller',button:0,xrRay:{space:'xr',origin:[0,0,0],direction:[0,0,-1]}},
      {type:'pointerup',id:1,device:'xr-controller',button:0,xrRay:{space:'xr',origin:[0,0,0],direction:[0,0,-1]}},
    ])
    if(digest!==g.digest())throw Error('drawing changed simulation')
    return {pair,reversed,bare,menu,pointed}
  },{width,height})
  console.log(JSON.stringify(result))
  assert.deepEqual(errors,[])
  for(const frame of Object.values(result))assert.deepEqual(frame.errors,[])
  for(const frame of [result.pair,result.reversed]){
    assert.equal(frame.n[1],16*16,'one shared HUD')
    assert.equal(frame.n[4],0)
    assert(frame.n[0]>100&&frame.n[3]>100,'world label must appear in both views')
  }
  const shift=(height/2)/Math.tan(25*Math.PI/180)/3
  assert(Math.abs(result.pair.x[0]-result.reversed.x[0]-shift)<1)
  assert(Math.abs(result.reversed.x[3]-result.pair.x[3]-shift)<1)
  assert.equal(result.bare.n[1]+result.bare.n[4],0,'flat HUD must not cover headset eyes')
  assert(result.bare.n[0]>100&&result.bare.n[3]>100)
  for(const frame of [result.menu,result.pointed]){
    assert(frame.n[2]>100&&frame.n[5]>100,'curved menu must appear in both eyes')
  }
  assert.deepEqual(result.pointed.input,[true,true],'controller ray must strike the curved panel')
},{content:'bench-courtyard',...opts,width,height})
