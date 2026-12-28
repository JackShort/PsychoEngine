// Keep a real glyph atlas live while replacing the world and its render targets.
// scripts/with-env node tests/e2e/ui-remount.mjs --content=bench-courtyard
import assert from 'node:assert/strict'
import {fixture} from '../runtime/harness.mjs'

const opts=Object.fromEntries(process.argv.slice(2).map(s=>s.replace(/^--/,'').split('=')))
const width=320,height=192
await fixture(async(page,errors)=>{
  const result=await page.evaluate(async({width,height})=>{
    const pack=await fetchItem('interface.pui')
    r.interface_load(pack)
    r.interface_apart=true
    const foundation=await fetchFoundation('',meta.pages)
    const digest=g.digest()
    const label='Resume 0123456789'
    const frame=async(w,h,text=label)=>{
      const children=text?[{tag:'text',props:{id:'caption'},text}]:[]
      r.interface_frame(JSON.stringify({
        pieces:[{tag:'screen',props:{id:'root'},children}],
        viewport:{size:[w,h],pixelRatio:1,scale:1},timeMs:16,
      }))
      r.interface_layer(g,1,true)
      const rgba=await r.interface_pixels()
      if(rgba.length!==w*h*4)throw Error('wrong size for '+w+'x'+h+': '+rgba.length)
      let visible=0,partial=0,solid=0
      for(let p=3;p<rgba.length;p+=4){
        if(!rgba[p])continue
        visible++
        if(rgba[p]===255)solid++
        else partial++
      }
      return {rgba,visible,partial,solid}
    }
    const first=await frame(width,height)
    const checks=[]
    const same=(name,a,b)=>{
      let mismatch=0
      for(let i=0;i<a.rgba.length;i++)if(a.rgba[i]!==b.rgba[i])mismatch++
      checks.push({name,visible:b.visible,mismatch})
    }
    same('steady',first,await frame(width,height))
    await r.replaceScene(g,g.tick(),JSON.stringify(meta),foundation,new Uint8Array(),undefined)
    same('scene',first,await frame(width,height))
    r.resize(width*2,height*2,1)
    const large=await frame(width*2,height*2)
    same('enlarged',large,await frame(width*2,height*2))
    await r.replaceModels(g,g.tick(),JSON.stringify(meta),foundation,new Uint8Array())
    same('models',large,await frame(width*2,height*2))
    r.resize(width,height,1)
    same('restored',first,await frame(width,height))
    const other=await frame(width,height,'Play')
    const blank=await frame(width,height,'')
    same('reused',first,await frame(width,height))
    // Mirror web/runtime.mjs::connect, including an authored, nonempty model.
    // No image or atlas resource from the first GPU device can be reused.
    const boot={viewport:{size:[width,height],pixelRatio:1,scale:1,reducedMotion:true},
      timeMs:520,events:[],model:{phase:'playing',opening:{kind:'replay',tick:2,ticks:8}}}
    const menu=async()=>{
      r.interface_frame(boot)
      r.interface_layer(g,1,true)
      const rgba=await r.interface_pixels()
      let visible=0
      for(let p=3;p<rgba.length;p+=4)if(rgba[p])visible++
      return {rgba,visible}
    }
    const before=await menu()
    const snapshot=r.interface_snapshot()
    if(!JSON.parse(snapshot).model)throw Error('empty UI snapshot')
    const Renderer=r.constructor
    r.free()
    window.r=await Renderer.connect(new OffscreenCanvas(width,height),g,JSON.stringify(meta),
      foundation,false,width,height,1,false)
    r.interface_load(pack)
    r.interface_restore(snapshot)
    r.interface_apart=true
    same('device',before,await menu())
    same('new atlas',first,await frame(width,height))
    return {visible:first.visible,partial:first.partial,solid:first.solid,other:other.visible,
      blank:blank.visible,checks,unchanged:g.digest()===digest}
  },{width,height})
  assert.deepEqual(errors,[])
  console.log('Glyphs across renderer changes',result)
  assert.ok(result.unchanged,'replacing presentation state changed simulation')
  assert.ok(result.visible>100&&result.partial>0&&result.solid>0,'expected antialiased text')
  assert.ok(result.other>0&&result.other<result.visible,'label change did not reshape')
  assert.equal(result.blank,0,'old label survived a clear')
  for(const check of result.checks){
    assert.ok(check.visible>100,check.name+' lost its glyphs')
    assert.equal(check.mismatch,0,check.name+' changed text pixels')
  }
},{content:'bench-courtyard',...opts,width,height})
